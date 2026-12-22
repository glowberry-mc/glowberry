//! Carries out command lines, and the functions they lead to.
//!
//! What is left to do waits on a stack of its own, so functions that call
//! each other without end run out of the game rule's budget, not of the
//! thread's stack. A command that has to wait for a chunk or a worker takes
//! the rest of its function with it.

use std::rc::Rc;

use smallvec::{SmallVec, smallvec};

use super::{
    chain::{Branch, Source, Store, condition, nbt},
    functions::{self, Filled, Library},
    *,
};

pub(super) type Branches = SmallVec<[Branch; 1]>;

/// Hears how each command outside a function went.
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
    Run::new(game).line(game, source, input, context, execute, &mut observe);
    // A player's commands leave the game where the player is.
    if reply.is_none_or(|conn| game.locate(conn).is_none()) {
        game.enter(home);
    }
}

pub(super) struct Run {
    library: Option<Rc<Library>>,
    /// What is left to do, the next last.
    tasks: Vec<Task>,
    /// Where in `tasks` the calls whose functions are under way sit.
    running: Vec<u32>,
    /// What is left of `limit`. Going through several steps of an `execute`
    /// can take it below zero.
    budget: i32,
    limit: i32,
    forks: usize,
}

enum Task {
    Lines(Lines),
    Calls(Box<Calls>),
    Rest(Box<Rest>),
}

/// The rest of a function.
struct Lines {
    function: u32,
    next: u32,
    filled: Option<Filled>,
    /// How many of `filled` have run.
    macros: u32,
    source: Source,
}

/// Where to find a line's text again.
#[derive(Clone)]
enum Line {
    Typed(Rc<str>),
    Stored { function: u32, line: u32 },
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

/// The functions one command calls.
struct Calls {
    /// One for each branch of the command, the next last.
    groups: Vec<Group>,
    kind: Kind,
    /// What the function under way has returned, and to how many branches.
    returned: Option<(Option<i32>, u32)>,
}

enum Kind {
    Function,
    /// `return run function`, which takes the first branch's answer.
    Return,
    /// `execute if|unless function`, and what follows it.
    Condition {
        unless: bool,
        rest: Box<Rest>,
    },
}

struct Group {
    branch: Branch,
    functions: SmallVec<[(u32, Option<Filled>); 1]>,
    next: usize,
    /// The sum of what has been returned, `None` inside once all have failed.
    result: Option<Option<i32>>,
    /// A function after the last one here couldn't be called.
    broken: bool,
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

impl Run {
    pub(super) fn new(game: &Game) -> Self {
        let rules = game.world.game_rules();
        let limit = rules
            .get_int("minecraft:max_command_sequence_length", 65536)
            .max(1);
        Self {
            library: functions::library(game),
            tasks: Vec::new(),
            running: Vec::new(),
            budget: limit,
            limit,
            forks: rules.get_int("minecraft:max_command_forks", 65536).max(0) as usize,
        }
    }

    /// Runs a parsed line that isn't in a function.
    fn line(
        mut self,
        game: &mut Game,
        source: Source,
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
            source,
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
    pub(super) fn function(mut self, game: &mut Game, source: Source, function: u32) {
        if self.start(game, source, function) {
            self.go_on(game, None, &mut |_| {});
        }
    }

    fn start(&mut self, game: &Game, source: Source, function: u32) -> bool {
        let Ok(filled) = functions::fill(game, function, None) else {
            return false;
        };
        let branch = Branch {
            source,
            stores: None,
        };
        self.tasks.push(Task::Calls(Box::new(Calls {
            groups: vec![Group {
                functions: smallvec![(function, filled)],
                ..Group::new(branch)
            }],
            kind: Kind::Function,
            returned: None,
        })));
        true
    }

    /// Calls what the last command's advancements reward, the first next.
    /// They run before the rest of the function that earned them.
    fn reward(&mut self, game: &mut Game) {
        let from = self.tasks.len();
        while let Some((source, function)) = functions::next_reward(game) {
            self.start(game, source, function);
        }
        self.tasks[from..].reverse();
    }

    /// Picks up after a command that had to wait.
    pub(super) fn resume(mut self, game: &mut Game, outcome: Option<i32>, returning: bool) {
        if returning {
            self.answer(outcome, 1);
        }
        self.go_on(game, None, &mut |_| {});
    }

    fn go_on(mut self, game: &mut Game, mut wait: Option<Wait>, observe: Observe<'_>) {
        loop {
            if let Some(wait) = wait {
                // As good as passed for a command block.
                observe(Some(1));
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
            if self.budget <= 0 {
                tracing::info!(
                    "Command execution stopped due to limit (executed {} commands)",
                    self.limit
                );
                return;
            }
            wait = match self.tasks.pop() {
                None => return,
                Some(Task::Lines(lines)) => self.next_line(game, lines, observe),
                Some(Task::Calls(calls)) => {
                    self.calls(game, calls, observe);
                    None
                }
                Some(Task::Rest(rest)) => {
                    let Rest { line, at, branches } = *rest;
                    self.parse(game, line, branches, at, observe)
                }
            };
        }
    }

    fn next_line(
        &mut self,
        game: &mut Game,
        mut lines: Lines,
        observe: Observe<'_>,
    ) -> Option<Wait> {
        let library = self.library.as_ref().expect("a function is running");
        let left = library.len(lines.function) - lines.next;
        if left == 0 {
            return None;
        }
        let line = if library.line(lines.function, lines.next).starts_with('$') {
            let filled = lines.filled.clone().expect("a macro is filled in first");
            lines.macros += 1;
            Line::Filled(filled, lines.macros - 1)
        } else {
            Line::Stored {
                function: lines.function,
                line: lines.next,
            }
        };
        lines.next += 1;
        let branch = Branch {
            source: lines.source,
            stores: None,
        };
        // Dropped early, a function that calls itself last takes less room.
        if left > 1 {
            self.tasks.push(Task::Lines(lines));
        }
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
        let library = self.library.clone();
        let text = match &line {
            Line::Typed(text) => text,
            Line::Stored { function, line } => library
                .as_ref()
                .expect("a function is running")
                .line(*function, *line),
            Line::Filled(lines, index) => &lines[*index as usize],
        };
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
            let mut reported = false;
            for branch in branches {
                let sender = branch.source.enter(game);
                if let Err(error) = branch.expand(game, sender, step, &mut next) {
                    // Report an unsupported destination once, even in a fork.
                    if error.key == nbt::UNSUPPORTED {
                        if !std::mem::replace(&mut reported, true) {
                            sender.reply(
                                game,
                                Text::plain(format!("{}: {}", error.key, step.path().raw))
                                    .color("red"),
                            );
                        }
                    } else if !at.forked {
                        error.send(game, sender, input);
                    }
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
                self.call(game, input, context, branches, at);
                None
            }
            Execute::Return => {
                let value = match context.get("value") {
                    Some(&Argument::Int(value)) => Some(value),
                    _ => None,
                };
                let times = branches.len() as u32;
                for store in branches.into_iter().filter_map(|branch| branch.stores) {
                    store.write(game, value);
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
        let mut branches = branches.into_iter();
        while let Some(branch) = branches.next() {
            if self.budget <= 0 {
                return None;
            }
            self.budget -= 1;
            let sender = branch.source.enter(game);
            context.result.set(None);
            let outcome = match execute {
                Execute::Condition => condition(game, sender, context, true),
                Execute::Native(f) | Execute::World(f) => {
                    f(game, sender, context).map(|()| context.result.get().unwrap_or(1))
                }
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
                if !self.running.is_empty() {
                    let branches: Branches = branches.collect();
                    if !at.returning && !branches.is_empty() {
                        self.tasks.push(Task::Rest(Box::new(Rest {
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
                // As good as passed for a command block. Stores wait.
                observe(Some(1));
                if at.returning {
                    return None;
                }
                continue;
            }
            let value = outcome.as_ref().ok().copied();
            if self.running.is_empty() {
                observe(value);
            }
            if let Some(store) = branch.stores {
                store.write(game, value);
            }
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
    ) {
        let mut groups = Vec::with_capacity(branches.len());
        for branch in branches {
            let sender = branch.source.enter(game);
            let fail = |game: &mut Game, error: CommandError| {
                if let Some(store) = &branch.stores {
                    store.write(game, None);
                }
                if !at.forked {
                    error.send(game, sender, input);
                }
            };
            let (names, arguments) = match functions::called(game, sender, context) {
                Ok(called) => called,
                Err(error) => {
                    fail(game, error);
                    continue;
                }
            };
            functions::announce(game, sender, &names);
            let mut functions = SmallVec::new();
            let mut broken = false;
            for function in names {
                match functions::fill(game, function, arguments.as_ref()) {
                    Ok(filled) => functions.push((function, filled)),
                    Err(error) => {
                        fail(game, error);
                        broken = true;
                        break;
                    }
                }
            }
            groups.push(Group {
                functions,
                broken,
                ..Group::new(branch)
            });
        }
        if groups.is_empty() {
            if at.returning {
                self.abandon();
            }
            return;
        }
        groups.reverse();
        self.tasks.push(Task::Calls(Box::new(Calls {
            groups,
            kind: if at.returning {
                Kind::Return
            } else {
                Kind::Function
            },
            returned: None,
        })));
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
        let mut groups = Vec::new();
        if let Ok(names) = functions::named(game, step) {
            for branch in branches {
                let mut group = Group::new(branch);
                for &function in &names {
                    match functions::fill(game, function, None) {
                        Ok(filled) => group.functions.push((function, filled)),
                        Err(_) => {
                            group.broken = true;
                            break;
                        }
                    }
                }
                groups.push(group);
            }
        }
        if groups.is_empty() {
            if at.returning {
                self.abandon();
            }
            return;
        }
        groups.reverse();
        self.tasks.push(Task::Calls(Box::new(Calls {
            groups,
            kind: Kind::Condition {
                unless: step.has_literal("unless"),
                rest: Box::new(Rest {
                    line: line.clone(),
                    at,
                    branches: Branches::new(),
                }),
            },
            returned: None,
        })));
    }

    /// Takes what the last function returned and starts the next.
    fn calls(&mut self, game: &mut Game, mut calls: Box<Calls>, observe: Observe<'_>) {
        if self.running.last() == Some(&(self.tasks.len() as u32)) {
            self.running.pop();
            let group = calls.groups.last_mut().expect("its function has ended");
            if let Some((value, times)) = calls.returned.take() {
                let function = group.functions[group.next - 1].0;
                let source = group.branch.source;
                if matches!(calls.kind, Kind::Function) {
                    for _ in 0..times {
                        let sum = group.result.unwrap_or_default();
                        group.result = Some(match (sum, value) {
                            (Some(sum), Some(value)) => Some(sum.wrapping_add(value)),
                            (sum, value) => sum.or(value),
                        });
                    }
                    if group.functions.len() == 1 {
                        group.result = Some(value);
                    }
                } else {
                    group.result = Some(value);
                    group.next = group.functions.len();
                }
                if !matches!(calls.kind, Kind::Condition { .. }) {
                    for _ in 0..times {
                        functions::report(game, source, function, value);
                    }
                }
                self.tasks.push(Task::Calls(calls));
                return;
            }
        }
        while let Some(group) = calls.groups.last_mut() {
            if let Some((function, filled)) = group.functions.get_mut(group.next) {
                self.budget -= 1;
                group.next += 1;
                let lines = Lines {
                    function: *function,
                    next: 0,
                    filled: filled.take(),
                    macros: 0,
                    source: group.branch.source.silenced(),
                };
                self.running.push(self.tasks.len() as u32);
                self.tasks.push(Task::Calls(calls));
                self.tasks.push(Task::Lines(lines));
                return;
            }
            let group = calls.groups.pop().expect("looked at above");
            let result = group.result;
            if let Kind::Condition { unless, rest } = &mut calls.kind {
                if matches!(result, Some(Some(value)) if value != 0) != *unless {
                    rest.branches.push(group.branch);
                }
                continue;
            }
            let returning = matches!(calls.kind, Kind::Return);
            if group.broken {
                // The failure has already been stored.
                if returning {
                    self.abandon();
                    return;
                }
                continue;
            }
            if let Some(value) = result {
                if self.running.is_empty() {
                    observe(value);
                }
                if let Some(store) = group.branch.stores {
                    store.write(game, value);
                }
            }
            if returning {
                return self.answer(result.flatten(), 1);
            }
        }
        if let Kind::Condition { rest, .. } = calls.kind {
            if !rest.branches.is_empty() {
                self.tasks.push(Task::Rest(rest));
            } else if rest.at.returning {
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
        let Some(&at) = self.running.last() else {
            self.tasks.clear();
            return None;
        };
        self.tasks.truncate(at as usize + 1);
        match self.tasks.last_mut() {
            Some(Task::Calls(calls)) => Some(calls),
            _ => unreachable!("`running` points at calls"),
        }
    }
}

impl Group {
    fn new(branch: Branch) -> Self {
        Self {
            branch,
            functions: SmallVec::new(),
            next: 0,
            result: None,
            broken: false,
        }
    }
}
