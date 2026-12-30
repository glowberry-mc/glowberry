//! Carries out command lines, and the functions they lead to.
//!
//! What is left to do waits on a stack of its own, so functions that call
//! each other without end run out of the game rule's budget, not of the
//! thread's stack. What waits is counted as vanilla counts it, and in bytes,
//! and a run that queues too much stops. A command that has to wait for a
//! chunk or a worker takes the rest of its function with it.

use std::{cell::Cell, rc::Rc, sync::Arc};

use smallvec::{SmallVec, smallvec};

use super::{
    chain::{Branch, Source, Store, condition},
    functions::{self, Called, Filled, Library, Refusal},
    *,
};
use crate::world::schedule::Event;

/// What can wait in a run, as vanilla counts it.
const MAX_WAITING: usize = 10_000_000;
/// The memory it can take. Vanilla's count alone would allow gigabytes.
const MAX_HELD: usize = 64 << 20;

pub(super) type Branches = SmallVec<[Branch; 1]>;

/// Hears how each command outside a function went. One that waits is heard
/// of when it has finished.
type Observe<'a> = &'a mut dyn FnMut(Option<i32>);

/// Runs a parsed line and every function it calls.
pub(super) fn line(
    game: &mut Game,
    sender: Sender,
    input: &str,
    context: &Context<'_>,
    execute: Execute,
    mut observe: impl FnMut(Option<i32>),
) {
    let home = game.dimension();
    let source = Source::new(game, sender);
    let reply = source.reply;
    Run::new(game, source).line(game, input, context, execute, &mut observe);
    // A player's commands leave the game where the player is.
    if reply.is_none_or(|conn| game.locate(conn).is_none()) {
        game.enter(home);
    }
}

/// Counts the bytes of what a run's branches share, which no one task owns.
#[derive(Default)]
pub(super) struct Held(Rc<Cell<usize>>);

impl Held {
    pub(super) fn charge(&self, bytes: usize) -> Charge {
        self.0.set(self.0.get() + bytes);
        Charge {
            held: Rc::clone(&self.0),
            bytes,
        }
    }
}

/// A part of [`Held`] that is given back when this is dropped.
pub(super) struct Charge {
    held: Rc<Cell<usize>>,
    bytes: usize,
}

impl Drop for Charge {
    fn drop(&mut self) {
        self.held.set(self.held.get() - self.bytes);
    }
}

/// What two stores cost has no part in whether they are the same.
impl PartialEq for Charge {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

pub(super) struct Run {
    /// The original caller gets runtime exceptions, even inside silent functions.
    /// Taking it ends this run before any further work is dispatched.
    caller: Option<Source>,
    /// What is left to do, the next last.
    tasks: Vec<Task>,
    /// What `tasks` adds up to.
    load: Load,
    /// What the stores its branches share take, wherever they wait.
    held: Held,
    /// Too much waits, so nothing more runs.
    full: bool,
    /// What is left of `limit`. Going through several steps of an `execute`
    /// can take it below zero.
    budget: i32,
    limit: i32,
    forks: usize,
    trace: Option<Box<diagnostics::Trace>>,
    /// The schedule this carries out.
    _event: Option<Arc<Event>>,
}

enum Task {
    Calls(Box<Calls>),
    Rest(Box<Rest>),
}

/// What a task keeps waiting.
#[derive(Clone, Copy, Default)]
struct Load {
    /// In vanilla's queue.
    entries: usize,
    bytes: usize,
}

/// Where to find a line's text again.
#[derive(Clone)]
enum Line {
    Typed(Rc<str>),
    Stored {
        library: Rc<Library>,
        function: u32,
        line: u32,
    },
    Filled(Filled, u32),
}

/// How far into its line a command is.
#[derive(Clone, Copy)]
struct At {
    /// Steps of the chain already taken.
    step: usize,
    level: u8,
    /// A fork's errors are dropped.
    forked: bool,
    /// After `return run`.
    returning: bool,
}

/// The rest of a line, for the branches it has left.
struct Rest {
    line: Line,
    at: At,
    branches: Branches,
}

/// The functions one command calls, and how far they have got.
struct Calls {
    /// Where the functions are. A reload replaces the game's own.
    library: Rc<Library>,
    /// Those of the call below when they are the same, as when a function
    /// calls itself.
    branches: Rc<[Branch]>,
    called: Called,
    /// What the branches call, the first next.
    plans: SmallVec<[Plan; 1]>,
    kind: Kind,
    /// The branch and the plan under way, and the function after the one
    /// under way.
    branch: u32,
    plan: u32,
    function: u32,
    /// The next line of the function under way and the end of it.
    line: u32,
    lines: u32,
    /// How many of its macro lines have run.
    macros: u32,
    under_way: bool,
    /// The sum of what this branch's functions have returned, `None` inside
    /// once all have failed.
    result: Option<Option<i32>>,
    /// What the function under way has returned, and to how many branches.
    returned: Option<(Option<i32>, u32)>,
    /// What this alone keeps on the heap, besides `kind`.
    bytes: usize,
}

/// What a run of branches calls. Vanilla reads the arguments of them all
/// before it calls the first, so branches with the same ones share a plan.
struct Plan {
    /// The branch after the last of these.
    end: u32,
    /// The functions to call. A later one couldn't be filled in if this is
    /// less than there are.
    count: u32,
    /// Each function's macro lines, or nothing if none has any.
    filled: Box<[Option<Filled>]>,
}

enum Kind {
    Function,
    /// `return run function`, which takes the first branch's answer.
    Return,
    /// `execute if|unless function`, and what follows it.
    Condition(Box<Condition>),
}

struct Condition {
    unless: bool,
    line: Line,
    at: At,
    /// The branches that go on.
    passed: Vec<u32>,
}

/// A command inside a function that has yet to finish.
struct Wait {
    source: Source,
    input: String,
    quiet: bool,
    stores: Option<Rc<Store>>,
    job: later::Job,
    returning: bool,
}

/// Fills in the functions a branch calls, up to one that can't be, and
/// says why that can't.
fn plan(
    game: &Game,
    library: &Library,
    called: Called,
    arguments: Option<&glowberry_nbt::Compound>,
    room: &mut usize,
) -> Result<(Plan, Option<CommandError>), Full> {
    let functions = called.functions(library);
    let mut count = functions.len();
    // Every plan of a tag with a macro in it has a slot for each member.
    let macros = functions.iter().any(|&function| library.is_macro(function));
    let slots = if macros { count } else { 0 };
    *room = room
        .checked_sub(size_of::<Plan>() + slots * size_of::<Option<Filled>>())
        .ok_or(Full)?;
    let mut filled = Vec::with_capacity(slots);
    let mut refusal = None;
    if macros {
        for &function in functions {
            match functions::fill(game, library, function, arguments, room) {
                Ok(lines) => filled.push(lines),
                Err(Refusal::Full) => return Err(Full),
                Err(Refusal::Error(error)) => {
                    count = filled.len();
                    refusal = Some(error);
                    break;
                }
            }
        }
    }
    let plan = Plan {
        end: 1,
        count: count as u32,
        filled: filled.into(),
    };
    Ok((plan, refusal))
}

impl Run {
    pub(super) fn new(game: &Game, caller: Source) -> Self {
        let rules = game.world.game_rules();
        let limit = rules
            .get_int("minecraft:max_command_sequence_length", 65536)
            .max(1);
        Self {
            caller: Some(caller),
            tasks: Vec::new(),
            load: Load::default(),
            held: Held::default(),
            full: false,
            budget: limit,
            limit,
            forks: rules.get_int("minecraft:max_command_forks", 65536).max(0) as usize,
            trace: None,
            _event: None,
        }
    }

    /// Names the schedule this carries out, which is saved for as long as
    /// the run is held.
    pub(super) fn scheduled_by(self, event: Option<&Arc<Event>>) -> Self {
        Self {
            _event: event.cloned(),
            ..self
        }
    }

    /// Runs a parsed line that isn't in a function.
    fn line(
        mut self,
        game: &mut Game,
        input: &str,
        context: &Context<'_>,
        execute: Execute,
        observe: Observe<'_>,
    ) {
        let at = At {
            step: 0,
            level: context.permission,
            forked: false,
            returning: false,
        };
        let branch = Branch {
            source: self.caller.expect("new run"),
            stores: None,
        };
        let line = Line::Typed(input.into());
        let wait = self.steps(
            game,
            &line,
            input,
            context,
            execute,
            smallvec![branch],
            at,
            observe,
        );
        self.go_on(game, wait, observe);
    }

    /// Calls a function no command asked for. One that needs arguments does
    /// nothing.
    pub(super) fn function(mut self, game: &mut Game, library: &Rc<Library>, function: u32) {
        if self.start(game, library, self.caller.expect("new run"), function) {
            self.go_on(game, None, &mut |_| {});
        }
    }

    fn start(&mut self, game: &Game, library: &Rc<Library>, source: Source, function: u32) -> bool {
        let called = Called::One(function);
        let Ok((plan, None)) = plan(game, library, called, None, &mut self.room()) else {
            return false;
        };
        let branch = Branch {
            source,
            stores: None,
        };
        let library = Rc::clone(library);
        let plans = smallvec![plan];
        self.queue(library, smallvec![branch], called, plans, Kind::Function);
        true
    }

    fn bytes(&self) -> usize {
        self.load.bytes + self.held.0.get()
    }

    /// The bytes that can still be held.
    fn room(&self) -> usize {
        MAX_HELD.saturating_sub(self.bytes())
    }

    /// Lines up calls, to run before anything already waiting.
    fn queue(
        &mut self,
        library: Rc<Library>,
        branches: Branches,
        called: Called,
        plans: SmallVec<[Plan; 1]>,
        kind: Kind,
    ) {
        let mut bytes = size_of::<Calls>() + size_of::<Task>();
        let below = self.under_way().map(|at| &self.tasks[at]);
        let branches = match below {
            Some(Task::Calls(calls)) if *calls.branches == *branches => Rc::clone(&calls.branches),
            _ => {
                bytes += size_of_val(&*branches);
                branches.into_iter().collect()
            }
        };
        if plans.spilled() {
            bytes += plans.capacity() * size_of::<Plan>();
        }
        for filled in plans.iter().map(|plan| &plan.filled) {
            bytes += size_of_val(&**filled);
            for line in filled.iter().flatten().flat_map(|lines| lines.iter()) {
                bytes += line.len() + size_of::<Box<str>>();
            }
        }
        self.push(Task::Calls(Box::new(Calls {
            library,
            branches,
            called,
            plans,
            kind,
            branch: 0,
            plan: 0,
            function: 0,
            line: 0,
            lines: 0,
            macros: 0,
            under_way: false,
            result: None,
            returned: None,
            bytes,
        })));
    }

    fn push(&mut self, task: Task) {
        let load = self.load_of(&task);
        self.load.entries += load.entries;
        self.load.bytes += load.bytes;
        self.full |= self.load.entries > MAX_WAITING || self.bytes() > MAX_HELD;
        self.tasks.push(task);
        #[cfg(test)]
        PEAK.set(PEAK.get().max(self.bytes()));
    }

    fn pop(&mut self) -> Option<Task> {
        let task = self.tasks.pop()?;
        let load = self.load_of(&task);
        self.load.entries -= load.entries;
        self.load.bytes -= load.bytes;
        Some(task)
    }

    /// Vanilla's part of this comes from recordings of where it stops. A
    /// branch yet to be called counts once, or twice for a tag. The rest of
    /// a function counts once however long it is, and what follows the first
    /// answer to a `return run` doesn't wait at all.
    fn load_of(&self, task: &Task) -> Load {
        let calls = match task {
            Task::Rest(rest) => {
                return Load {
                    entries: 1,
                    bytes: size_of::<Rest>()
                        + size_of::<Task>()
                        + rest.branches.len() * size_of::<Branch>(),
                };
            }
            Task::Calls(calls) => calls,
        };
        let several = calls.called.functions(&calls.library).len() > 1;
        let waiting = calls.branches.len() - calls.branch as usize;
        let (branch, under_way, bytes) = match &calls.kind {
            Kind::Condition(condition) => (
                1,
                2 + usize::from(several),
                size_of::<Condition>() + condition.passed.capacity() * size_of::<u32>(),
            ),
            Kind::Function => (1 + usize::from(several), usize::from(several), 0),
            Kind::Return => (0, 0, 0),
        };
        let mut entries = waiting * branch;
        if calls.under_way {
            entries += under_way + usize::from(calls.line < calls.lines);
            entries -= branch;
        }
        Load {
            entries,
            bytes: calls.bytes + bytes,
        }
    }

    /// Where the call whose function is under way sits.
    fn under_way(&self) -> Option<usize> {
        self.tasks
            .iter()
            .rposition(|task| matches!(task, Task::Calls(calls) if calls.under_way))
    }

    /// Calls what the last command's advancements reward, the first next.
    /// They run before the rest of the function that earned them.
    fn reward(&mut self, game: &mut Game) {
        let from = self.tasks.len();
        while let Some((library, source, function)) = functions::next_reward(game) {
            self.start(game, &library, source, function);
        }
        self.tasks[from..].reverse();
    }

    /// Picks up after a command that had to wait.
    pub(super) fn resume(
        mut self,
        game: &mut Game,
        outcome: Option<i32>,
        returning: bool,
        observe: Observe<'_>,
    ) {
        // A reward goes on whoever earned it, but not what earned it.
        if let Some(source) = self.tasks.first().and_then(Task::source)
            && !source.may_go_on(game)
        {
            for task in std::mem::take(&mut self.tasks) {
                if task.source().is_some_and(Source::is_trusted) {
                    self.tasks.push(task);
                }
            }
            self.load = self.tasks.iter().map(|task| self.load_of(task)).sum();
        }
        if returning {
            self.answer(outcome, 1);
        }
        self.go_on(game, None, observe);
    }

    pub(super) fn trace_result(&mut self, outcome: &Result<i32, CommandError>) {
        if let Some(trace) = &mut self.trace {
            let line = match outcome {
                Ok(n) => format!("Result {n}"),
                Err(error) => format!("Failed {}", error.key),
            };
            trace.line(self.tasks.len(), &line);
        }
    }

    pub(super) fn abort(&mut self, game: &Game, error: CommandError) {
        if let Some(caller) = self.caller.take() {
            error.send(game, Sender::Branch(caller), "");
        }
    }

    fn store(&mut self, game: &mut Game, branch: &Branch, value: Option<i32>) -> Option<()> {
        if let Some(store) = &branch.stores
            && let Err(error) = store.write(game, value)
        {
            self.abort(game, error);
            return None;
        }
        Some(())
    }

    fn go_on(mut self, game: &mut Game, mut wait: Option<Wait>, observe: Observe<'_>) {
        while self.caller.is_some() {
            if let Some(wait) = wait {
                later::hold(
                    game,
                    later::Held {
                        source: wait.source,
                        input: wait.input,
                        quiet: wait.quiet,
                        stores: wait.stores,
                        job: wait.job,
                        then: Some((Box::new(self), wait.returning)),
                    },
                );
                return;
            }
            // A function that has returned says so first.
            if !matches!(self.tasks.last(), Some(Task::Calls(calls)) if calls.returned.is_some()) {
                self.reward(game);
            }
            if self.full {
                tracing::error!(
                    "Command execution stopped due to command queue overflow (max {MAX_WAITING}, or {} MiB)",
                    MAX_HELD >> 20
                );
                return;
            }
            if self.budget <= 0 {
                tracing::info!(
                    "Command execution stopped due to limit (executed {} commands)",
                    self.limit
                );
                return;
            }
            wait = match self.tasks.last() {
                None => return,
                Some(Task::Calls(calls)) if calls.line < calls.lines => {
                    self.next_line(game, observe)
                }
                Some(_) => match self.pop() {
                    Some(Task::Rest(rest)) => {
                        let Rest { line, at, branches } = *rest;
                        self.parse(game, line, branches, at, observe)
                    }
                    Some(Task::Calls(calls)) => {
                        self.calls(game, calls, observe);
                        None
                    }
                    None => unreachable!("looked at above"),
                },
            };
        }
    }

    fn next_line(&mut self, game: &mut Game, observe: Observe<'_>) -> Option<Wait> {
        let traced = self.trace.is_some() && self.tasks.len() == 1;
        let Some(Task::Calls(calls)) = self.tasks.last_mut() else {
            unreachable!("a function is running")
        };
        let library = &calls.library;
        let function = calls.called.functions(library)[calls.function as usize - 1];
        let line = if library.line(function, calls.line).starts_with('$') {
            let filled = &calls.plans[calls.plan as usize].filled;
            let filled = filled[calls.function as usize - 1].clone();
            calls.macros += 1;
            Line::Filled(
                filled.expect("a macro is filled in first"),
                calls.macros - 1,
            )
        } else {
            Line::Stored {
                library: Rc::clone(library),
                function,
                line: calls.line,
            }
        };
        calls.line += 1;
        if calls.line == calls.lines {
            self.load.entries -= 1;
        }
        let caller = &calls.branches[calls.branch as usize];
        let branch = Branch {
            source: caller.source.silenced(),
            // A trace stores each command's result as it runs. A skipped
            // command or a limit reached before one runs leaves it alone.
            stores: if traced { caller.stores.clone() } else { None },
        };
        let at = At {
            step: 0,
            level: game.shared.config.function_permission_level,
            forked: false,
            returning: false,
        };
        self.parse(game, line, smallvec![branch], at, observe)
    }

    fn parse(
        &mut self,
        game: &mut Game,
        line: Line,
        branches: Branches,
        at: At,
        observe: Observe<'_>,
    ) -> Option<Wait> {
        let text = match &line {
            Line::Typed(text) => text,
            Line::Stored {
                library,
                function,
                line,
            } => library.line(*function, *line),
            Line::Filled(lines, index) => &lines[*index as usize],
        };
        if at.step == 0
            && let Some(trace) = &mut self.trace
        {
            trace.line(self.tasks.len().saturating_sub(1), text);
        }
        let parsed = game.commands.dispatcher.parse(text, 0, at.level);
        // Every line parsed when it was loaded, but a plugin may have gone.
        let execute = parsed.execute.filter(|_| parsed.cursor == text.len())?;
        let mut context = &parsed.context;
        for _ in 0..at.step {
            context = context.next.as_deref()?;
        }
        self.steps(game, &line, text, context, execute, branches, at, observe)
    }

    /// Takes a line's branches through the steps before its command, then
    /// runs that.
    #[allow(clippy::too_many_arguments)]
    fn steps(
        &mut self,
        game: &mut Game,
        line: &Line,
        input: &str,
        mut context: &Context<'_>,
        execute: Execute,
        mut branches: Branches,
        mut at: At,
        observe: Observe<'_>,
    ) -> Option<Wait> {
        while let Some(inner) = context.next.as_deref() {
            at.step += 1;
            let step = std::mem::replace(&mut context, inner);
            if step.has_literal("return") {
                at.returning = true;
                continue;
            }
            if step.has_literal("run") {
                continue;
            }
            // A summon changes the executor but does not itself fork the chain.
            at.forked |= (step.get("targets").is_some() && !step.has_literal("store"))
                || step.has_literal("on")
                || step.has_literal("if")
                || step.has_literal("unless");
            if step.has_literal("function") {
                self.ask(game, line, step, branches, at);
                return None;
            }
            self.budget = self.budget.saturating_sub(1);
            let mut next = Branches::new();
            for branch in branches {
                let sender = branch.source.enter(game);
                if let Err(error) = branch.expand(game, sender, step, &mut next, &self.held)
                    && !at.forked
                {
                    error.send(game, sender, input);
                }
                if size_of_val(&*next) >= self.room() {
                    self.full = true;
                    return None;
                }
                if next.len() >= self.forks {
                    if !at.forked {
                        let limit = (self.forks as i32).into();
                        CommandError::with_args("command.forkLimit", [limit], None)
                            .send(game, sender, input);
                    }
                    if at.returning {
                        self.abandon();
                    }
                    return None;
                }
            }
            if next.is_empty() {
                if at.returning {
                    self.answer(None, 1);
                }
                return None;
            }
            branches = next;
        }
        match execute {
            Execute::Function => {
                self.call(game, input, context, branches, at)?;
                None
            }
            Execute::Return => {
                let value = match context.get("value") {
                    Some(&Argument::Int(value)) => Some(value),
                    _ => None,
                };
                let times = branches.len() as u32;
                if self.under_way().is_none() {
                    (0..times).for_each(|_| observe(value));
                }
                for branch in &branches {
                    self.store(game, branch, value)?;
                }
                self.answer(value, times);
                None
            }
            _ => self.commands(game, line, input, context, execute, branches, at, observe),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn commands(
        &mut self,
        game: &mut Game,
        line: &Line,
        input: &str,
        context: &Context<'_>,
        execute: Execute,
        branches: Branches,
        at: At,
        observe: Observe<'_>,
    ) -> Option<Wait> {
        let mut refused = false;
        let in_function = self.under_way().is_some();
        let mut branches = branches.into_iter();
        while let Some(branch) = branches.next() {
            if self.budget <= 0 {
                return None;
            }
            self.budget -= 1;
            let sender = branch.source.enter(game);
            let outcome = match execute {
                Execute::Condition => condition(game, sender, context, true),
                Execute::Native(f) => f(game, sender, context),
                #[cfg(feature = "plugins")]
                Execute::Plugin { slot, handler } => sender.player().map(|i| {
                    game.plugin_command(i, slot, handler);
                    1
                }),
                Execute::Guest => Err(CommandError::new(
                    "Fabric commands cannot run through execute",
                )),
                Execute::Function | Execute::Return => unreachable!("handled by the caller"),
            };
            if let Some(job) = context.later.take() {
                let wait = Wait {
                    source: branch.source,
                    input: input.to_owned(),
                    quiet: at.forked,
                    stores: branch.stores,
                    job,
                    returning: at.returning,
                };
                // A read-only store can end the run. Don't start its next fork
                // while the first command is still waiting.
                if in_function
                    || wait
                        .stores
                        .as_ref()
                        .is_some_and(|s| s.writes_read_only_score(game))
                {
                    let branches: Branches = branches.collect();
                    if !at.returning && !branches.is_empty() {
                        self.push(Task::Rest(Box::new(Rest {
                            line: line.clone(),
                            at,
                            branches,
                        })));
                    }
                    return Some(wait);
                }
                // Nothing comes after this but its own forks, which can look
                // for their chunks together.
                later::hold(
                    game,
                    later::Held {
                        source: wait.source,
                        input: wait.input,
                        quiet: wait.quiet,
                        stores: wait.stores,
                        job: wait.job,
                        then: None,
                    },
                );
                if at.returning {
                    return None;
                }
                continue;
            }
            if let Err(
                error @ CommandError {
                    exception: Some(_), ..
                },
            ) = outcome
            {
                self.abort(game, error);
                return None;
            }
            let value = outcome.as_ref().ok().copied();
            self.trace_result(&outcome);
            if !in_function {
                observe(value);
            }
            self.store(game, &branch, value)?;
            // Reported once, even in a fork.
            let mut full = |error: &CommandError| {
                error.key == later::FULL && !std::mem::replace(&mut refused, true)
            };
            if let Err(error) = outcome
                && (!at.forked || full(&error))
            {
                error.send(game, sender, input);
            }
            if at.returning {
                self.answer(value, 1);
                return None;
            }
        }
        None
    }

    /// Lines up the functions every branch of a `/function` calls.
    fn call(
        &mut self,
        game: &mut Game,
        input: &str,
        context: &Context<'_>,
        branches: Branches,
        at: At,
    ) -> Option<()> {
        let mut kept = Branches::new();
        let mut plans: SmallVec<[Plan; 1]> = SmallVec::new();
        let mut room = self.room();
        let library = functions::library(game);
        let named = functions::named(game, context);
        let tracing = context.has_literal("debug");
        // What the last plan was made with, and why it stops short.
        let mut last = None;
        for branch in branches {
            let sender = branch.source.enter(game);
            let fail = |run: &mut Self, game: &mut Game, error: &CommandError| {
                run.store(game, &branch, None)?;
                if !at.forked {
                    error.clone().send(game, sender, input);
                }
                Some(())
            };
            let arguments = functions::arguments(game, sender, context);
            let (called, arguments) = match (&named, arguments) {
                (Ok(called), Ok(arguments)) => (*called, arguments),
                (_, Err(error)) => {
                    fail(self, game, &error)?;
                    continue;
                }
                (Err(error), _) => {
                    fail(self, game, error)?;
                    continue;
                }
            };
            if tracing {
                let trace = if at.returning {
                    Err(CommandError::new("commands.debug.function.noReturnRun"))
                } else if self.under_way().is_some() {
                    Err(CommandError::new("commands.debug.function.noRecursion"))
                } else {
                    diagnostics::Trace::begin(game)
                };
                match trace {
                    Ok(trace) => self.trace = Some(trace),
                    Err(error) => {
                        fail(self, game, &error)?;
                        continue;
                    }
                }
            } else {
                functions::announce(game, sender, called);
            }
            if last.as_ref().is_none_or(|(with, _)| *with != arguments) {
                let library = library.as_ref().expect("the functions were found");
                let plan = plan(game, library, called, arguments.as_deref(), &mut room);
                let Ok((plan, refusal)) = plan else {
                    self.full = true;
                    return None;
                };
                let refusal = refusal.map(|error| {
                    if tracing {
                        return error;
                    }
                    let id = called.functions(library)[plan.count as usize];
                    CommandError::with_args(
                        "commands.function.instantiationFailure",
                        [
                            library.name(id).to_owned().into(),
                            Text::translate(error.key, error.args).into(),
                        ],
                        None,
                    )
                });
                plans.push(plan);
                last = Some((arguments, refusal));
            }
            if let Some((_, Some(refusal))) = &last {
                if tracing {
                    // Tracing reports the functions it could prepare, even
                    // when that leaves an empty file. No command ran to store.
                    if !at.forked {
                        refusal.clone().send(game, sender, input);
                    }
                } else {
                    fail(self, game, refusal)?;
                }
            }
            kept.push(branch);
            plans.last_mut().expect("made above").end = kept.len() as u32;
            if tracing {
                // A trace follows only the first executor of a fork.
                break;
            }
        }
        let (Some(library), Ok(called), false) = (library, named, kept.is_empty()) else {
            if at.returning {
                self.abandon();
            }
            return None;
        };
        let kind = if at.returning {
            Kind::Return
        } else {
            Kind::Function
        };
        self.queue(library, kept, called, plans, kind);
        Some(())
    }

    /// Lines up the functions an `execute if|unless function` asks. A branch
    /// whose function is missing goes no further, even for `unless`.
    fn ask(
        &mut self,
        game: &mut Game,
        line: &Line,
        step: &Context<'_>,
        branches: Branches,
        at: At,
    ) {
        let library = functions::library(game);
        let named = functions::named(game, step);
        let (Some(library), Ok(called), false) = (library, named, branches.is_empty()) else {
            if at.returning {
                self.abandon();
            }
            return;
        };
        let Ok((mut plan, _)) = plan(game, &library, called, None, &mut self.room()) else {
            self.full = true;
            return;
        };
        plan.end = branches.len() as u32;
        let condition = Condition {
            unless: step.has_literal("unless"),
            line: line.clone(),
            at,
            passed: Vec::new(),
        };
        let kind = Kind::Condition(Box::new(condition));
        self.queue(library, branches, called, smallvec![plan], kind);
    }

    /// Takes what the last function returned and starts the next.
    fn calls(&mut self, game: &mut Game, mut calls: Box<Calls>, observe: Observe<'_>) {
        let library = Rc::clone(&calls.library);
        let functions = calls.called.functions(&library);
        if std::mem::take(&mut calls.under_way)
            && let Some((value, times)) = calls.returned.take()
        {
            let count = calls.plans[calls.plan as usize].count;
            if matches!(calls.kind, Kind::Function) {
                for _ in 0..times {
                    let sum = calls.result.unwrap_or_default();
                    calls.result = Some(match (sum, value) {
                        (Some(sum), Some(value)) => Some(sum.wrapping_add(value)),
                        (sum, value) => sum.or(value),
                    });
                }
                if count == 1 {
                    calls.result = Some(value);
                }
            } else {
                calls.result = Some(value);
            }
            if self.trace.is_none() && !matches!(calls.kind, Kind::Condition(_)) {
                let source = calls.branches[calls.branch as usize].source;
                let function = functions[calls.function as usize - 1];
                for _ in 0..times {
                    functions::report(game, source, library.name(function), value);
                }
            }
            if !matches!(calls.kind, Kind::Function) {
                calls.function = count;
            }
            return self.push(Task::Calls(calls));
        }
        let in_function = self.under_way().is_some();
        while (calls.branch as usize) < calls.branches.len() {
            let plan = &calls.plans[calls.plan as usize];
            if calls.function < plan.count {
                self.budget -= 1;
                let id = functions[calls.function as usize];
                calls.lines = library.len(id);
                if let Some(trace) = &mut self.trace {
                    trace.line(self.tasks.len(), library.name(id));
                }
                calls.function += 1;
                calls.line = 0;
                calls.macros = 0;
                calls.under_way = true;
                return self.push(Task::Calls(calls));
            }
            let broken = (plan.count as usize) < functions.len();
            let result = calls.result.take();
            let index = calls.branch;
            calls.branch += 1;
            calls.function = 0;
            if calls.branch == plan.end {
                calls.plan += 1;
            }
            if let Kind::Condition(condition) = &mut calls.kind {
                if matches!(result, Some(Some(value)) if value != 0) != condition.unless {
                    condition.passed.push(index);
                }
                continue;
            }
            if !in_function && let Some(trace) = self.trace.take() {
                let sender = calls.branches[index as usize].source.enter(game);
                trace.finish(game, sender, &library, &functions[..plan.count as usize]);
            }
            let returning = matches!(calls.kind, Kind::Return);
            if broken {
                // An ordinary call already stored failure. Traces only store commands that ran.
                if returning {
                    self.abandon();
                    return;
                }
                continue;
            }
            if let Some(value) = result {
                if !in_function {
                    observe(value);
                }
                if self
                    .store(game, &calls.branches[index as usize], value)
                    .is_none()
                {
                    return;
                }
            }
            if returning {
                return self.answer(result.flatten(), 1);
            }
        }
        if let Kind::Condition(condition) = calls.kind {
            let Condition {
                line, at, passed, ..
            } = *condition;
            if !passed.is_empty() {
                let branches = passed.iter().map(|&index| &calls.branches[index as usize]);
                self.push(Task::Rest(Box::new(Rest {
                    line,
                    at,
                    branches: branches.cloned().collect(),
                })));
            } else if at.returning {
                self.answer(None, 1);
            }
        }
    }

    /// Ends the function under way with a value, or `None` for a failure.
    /// Each branch that returned at once counts in `times`.
    fn answer(&mut self, value: Option<i32>, times: u32) {
        if let Some(calls) = self.abandon() {
            calls.returned = Some((value, times));
        }
    }

    /// Ends the function under way without an answer.
    fn abandon(&mut self) -> Option<&mut Calls> {
        let at = self.under_way();
        while self.tasks.len() > at.map_or(0, |at| at + 1) {
            self.pop();
        }
        let Some(Task::Calls(calls)) = self.tasks.last_mut() else {
            return None;
        };
        if calls.line < calls.lines {
            calls.line = calls.lines;
            self.load.entries -= 1;
        }
        Some(calls)
    }
}

/// There is no room for more.
struct Full;

impl Task {
    /// Who a task's commands belong to. Its branches share an owner.
    fn source(&self) -> Option<Source> {
        let branches = match self {
            Self::Calls(calls) => &*calls.branches,
            Self::Rest(rest) => &*rest.branches,
        };
        branches.first().map(|branch| branch.source)
    }
}

impl std::iter::Sum for Load {
    fn sum<I: Iterator<Item = Self>>(loads: I) -> Self {
        loads.fold(Self::default(), |sum, load| Self {
            entries: sum.entries + load.entries,
            bytes: sum.bytes + load.bytes,
        })
    }
}

#[cfg(test)]
thread_local! {
    /// The most bytes any run on this thread has held.
    pub(super) static PEAK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
