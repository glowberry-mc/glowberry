//! What command blocks and command minecarts keep.

use std::sync::Arc;

use glowberry_data::{BlockId, block as blocks};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::packets::block::BlockPos;

use crate::block::command::CommandSwitch;

pub const ID: &str = "minecraft:command_block";

/// A command and how it last went. A block and a cart save it alike.
#[derive(Clone, Debug)]
pub struct Orders {
    pub command: Arc<str>,
    /// How many times it succeeded, which is what comparators read.
    pub successes: i32,
    /// Whether it keeps its output and tells operators of it.
    pub track: bool,
    pub output: Option<Tag>,
    /// Whether it notes when it ran, which also keeps it to once a tick.
    pub record: bool,
    pub last_run: Option<i64>,
}

impl Default for Orders {
    fn default() -> Self {
        Self {
            command: Arc::default(),
            successes: 0,
            track: true,
            output: None,
            record: true,
            last_run: None,
        }
    }
}

/// What to do about a command that is due.
#[derive(Debug, PartialEq)]
pub enum Start {
    /// It has run this tick already.
    Already,
    /// There was nothing to run, but what follows still goes on.
    Nothing,
    Run(Arc<str>),
}

impl Orders {
    const KEYS: [&str; 6] = [
        "Command",
        "SuccessCount",
        "TrackOutput",
        "LastOutput",
        "UpdateLastExecution",
        "LastExecution",
    ];

    pub fn read(nbt: &Compound) -> Self {
        let track = nbt.bool("TrackOutput").unwrap_or(true);
        let record = nbt.bool("UpdateLastExecution").unwrap_or(true);
        let is_text = |tag: &&Tag| {
            tag.as_str().is_some() || tag.as_compound().is_some() || tag.as_list().is_some()
        };
        Self {
            command: nbt.str("Command").unwrap_or_default().into(),
            successes: nbt.int("SuccessCount").unwrap_or(0),
            track,
            output: nbt
                .get("LastOutput")
                .filter(|_| track)
                .filter(is_text)
                .cloned(),
            record,
            last_run: nbt.long("LastExecution").filter(|&at| record && at >= 0),
        }
    }

    pub fn write(&self, nbt: &mut Compound) {
        nbt.insert("Command", &*self.command);
        nbt.insert("SuccessCount", self.successes);
        nbt.insert("TrackOutput", self.track);
        match &self.output {
            Some(output) if self.track => nbt.insert("LastOutput", output.clone()),
            _ => nbt.remove("LastOutput"),
        };
        nbt.insert("UpdateLastExecution", self.record);
        match self.last_run {
            Some(at) if self.record => nbt.insert("LastExecution", at),
            _ => nbt.remove("LastExecution"),
        };
    }

    /// Clears what the last run left and says whether to go ahead. `works`
    /// is the `command_blocks_work` rule.
    pub fn start(&mut self, now: i64, works: bool) -> Start {
        if self.last_run == Some(now) {
            return Start::Already;
        }
        if self.command.eq_ignore_ascii_case("Searge") {
            self.output = Some(Tag::string("#itzlipofutzli"));
            self.successes = 1;
            return Start::Nothing;
        }
        self.successes = 0;
        if !works || self.command.is_empty() {
            self.ran(now);
            return Start::Nothing;
        }
        self.output = None;
        Start::Run(Arc::clone(&self.command))
    }

    pub fn finish(&mut self, now: i64, successes: i32, output: Option<Tag>) {
        self.successes = successes;
        self.output = output.filter(|_| self.track);
        self.ran(now);
    }

    fn ran(&mut self, now: i64) {
        self.last_run = self.record.then_some(now);
    }

    /// New orders from the editor.
    pub fn replace(&mut self, command: &str, track: bool) {
        self.command = command.into();
        self.successes = 0;
        self.track = track;
        if !track {
            self.output = None;
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct CommandBlock {
    pub orders: Orders,
    pub powered: bool,
    pub auto: bool,
    pub met: bool,
    pub name: Option<Tag>,
    /// Anything else that was saved with it.
    extra: Option<Box<Compound>>,
}

impl CommandBlock {
    /// One that was just put down without data. A chain block starts active.
    pub fn new(block: BlockId) -> Self {
        Self {
            auto: block == blocks::CHAIN_COMMAND_BLOCK.block(),
            ..Self::default()
        }
    }

    pub fn load(mut nbt: Compound) -> Self {
        let flag = |key| nbt.bool(key).unwrap_or(false);
        let (orders, powered, auto, met) = (
            Orders::read(&nbt),
            flag("powered"),
            flag("auto"),
            flag("conditionMet"),
        );
        let name = nbt.remove("CustomName");
        for key in ["id", "x", "y", "z", "keepPacked"]
            .iter()
            .chain(&["powered", "auto", "conditionMet"])
            .chain(&Orders::KEYS)
        {
            nbt.remove(key);
        }
        if nbt.compound("components").is_some_and(Compound::is_empty) {
            nbt.remove("components");
        }
        Self {
            orders,
            powered,
            auto,
            met,
            name,
            extra: (!nbt.is_empty()).then(|| Box::new(nbt)),
        }
    }

    pub fn save(&self, mut nbt: Compound) -> Compound {
        nbt.insert("components", Compound::new());
        for (key, value) in self.extra.iter().flat_map(|extra| extra.iter()) {
            nbt.insert(key, value.clone());
        }
        self.write(&mut nbt);
        nbt
    }

    /// What the editor on an operator's screen shows.
    pub fn editor(&self) -> Compound {
        let mut nbt = Compound::new();
        self.write(&mut nbt);
        nbt
    }

    fn write(&self, nbt: &mut Compound) {
        self.orders.write(nbt);
        if let Some(name) = &self.name {
            nbt.insert("CustomName", name.clone());
        }
        nbt.insert("powered", self.powered);
        nbt.insert("auto", self.auto);
        nbt.insert("conditionMet", self.met);
    }

    pub fn switch(&self) -> CommandSwitch {
        CommandSwitch {
            powered: self.powered,
            auto: self.auto,
            met: self.met,
            successes: self.orders.successes,
        }
    }
}

impl super::BlockEntity {
    pub fn as_command(&self) -> Option<&CommandBlock> {
        match &self.data {
            super::BlockEntityData::Command(block) => Some(block),
            _ => None,
        }
    }

    pub fn as_command_mut(&mut self) -> Option<&mut CommandBlock> {
        match &mut self.data {
            super::BlockEntityData::Command(block) => Some(block),
            _ => None,
        }
    }
}

impl crate::world::World {
    pub fn command_block(&self, pos: BlockPos) -> Option<&CommandBlock> {
        self.block_entity(pos)?.as_command()
    }

    pub fn command_block_mut(&mut self, pos: BlockPos) -> Option<&mut CommandBlock> {
        self.block_entity(pos)?.as_command()?;
        self.block_entity_mut(pos)?.as_command_mut()
    }
}
