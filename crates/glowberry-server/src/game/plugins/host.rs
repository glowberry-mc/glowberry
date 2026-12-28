use glowberry_mod_api::{ClientAction, ClientEvent};
use std::{
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

use glowberry_plugin::{ABI_VERSION, MAX_TEXT_BYTES};
use tracing::{info, warn};
use wasmtime::{
    AsContextMut, Caller, Engine, Instance, Linker, Memory, Module, Result, Store, StoreLimits,
    StoreLimitsBuilder, TypedFunc, bail,
};

use super::{cache, valid_name};
use crate::rng::Rng;

const FUEL: u64 = 100_000;
const MAX_MEMORY: usize = 8 * 1024 * 1024;
const MAX_ACTIONS: usize = 16;
const MAX_COMMANDS: usize = 16;
pub(super) const MAX_PLUGINS: usize = 32;
pub(in crate::game) const CHAT: u8 = 1;

pub(super) enum Action {
    Teleport { position: [f64; 3], feedback: bool },
    SendMessage(String),
    Client(u64, ClientAction),
}

pub(super) struct Registration {
    pub name: String,
    pub level: u8,
    pub handler: i32,
}

struct State {
    id: u64,
    limits: StoreLimits,
    registering: bool,
    commands: Vec<Registration>,
    player: Option<i32>,
    actions: Vec<Action>,
    rng: Rng,
}

impl State {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            limits: StoreLimitsBuilder::new()
                .memory_size(MAX_MEMORY)
                .memories(1)
                .table_elements(4096)
                .tables(1)
                .instances(1)
                .trap_on_grow_failure(true)
                .build(),
            registering: false,
            commands: Vec::new(),
            player: None,
            actions: Vec::new(),
            rng: crate::rng::new(),
        }
    }

    fn can_queue(&self, player: i32) -> bool {
        self.player == Some(player) && self.actions.len() < MAX_ACTIONS
    }
}

struct Chat {
    buffer: TypedFunc<i32, i32>,
    call: TypedFunc<(i32, i32, i32), i32>,
    memory: Memory,
}

struct Client {
    buffer: TypedFunc<(), i32>,
    call: TypedFunc<(i32, i32, i32, i32), ()>,
    memory: Memory,
}

pub(super) struct Plugin {
    client: Option<Client>,
    pub name: String,
    pub commands: Vec<Registration>,
    store: Store<State>,
    command: Option<TypedFunc<(i32, i32), ()>>,
    chat: Option<Chat>,
}

impl Plugin {
    pub(super) fn new(name: String, module: &Module) -> Result<Self> {
        let mut store = Store::new(module.engine(), State::new());
        store.limiter(|state| &mut state.limits);
        store.set_fuel(FUEL)?;
        let instance = linker(module.engine())?.instantiate(&mut store, module)?;
        let version = instance
            .get_typed_func::<(), i32>(&mut store, "glowberry_abi")?
            .call(&mut store, ())?;
        if version != ABI_VERSION {
            bail!("unsupported plugin ABI {version}, expected {ABI_VERSION}");
        }

        if let Some(init) = optional_export::<(), ()>(&instance, &mut store, "glowberry_init")? {
            store.data_mut().registering = true;
            init.call(&mut store, ())?;
            store.data_mut().registering = false;
        }
        let commands = std::mem::take(&mut store.data_mut().commands);
        let command = optional_export(&instance, &mut store, "glowberry_command")?;
        if !commands.is_empty() && command.is_none() {
            bail!("registered commands require glowberry_command");
        }

        let chat = if let Some(call) = optional_export(&instance, &mut store, "on_chat")? {
            Some(Chat {
                buffer: instance.get_typed_func(&mut store, "glowberry_buffer")?,
                call,
                memory: instance
                    .get_memory(&mut store, "memory")
                    .ok_or_else(|| wasmtime::format_err!("on_chat requires exported memory"))?,
            })
        } else {
            None
        };
        let client = if let Some(call) = optional_export(&instance, &mut store, "on_client")? {
            Some(Client {
                buffer: instance.get_typed_func(&mut store, "glowberry_client_buffer")?,
                call,
                memory: instance
                    .get_memory(&mut store, "memory")
                    .ok_or_else(|| wasmtime::format_err!("on_client requires exported memory"))?,
            })
        } else {
            None
        };
        Ok(Self {
            client,
            name,
            store,
            commands,
            command,
            chat,
        })
    }

    fn chat(&mut self, player: i32, text: &str) -> Result<(bool, Vec<Action>)> {
        let chat = self.chat.as_ref().expect("subscribed to chat");
        let store = &mut self.store;
        store.set_fuel(FUEL)?;
        let len = text.len() as i32;
        let offset = chat.buffer.call(&mut *store, len)?;
        chat.memory
            .write(&mut *store, offset as u32 as usize, text.as_bytes())?;

        store.data_mut().player = Some(player);
        let result = chat.call.call(&mut *store, (player, offset, len))?;
        let cancel = match result {
            0 => false,
            1 => true,
            _ => bail!("on_chat returned {result}, expected 0 or 1"),
        };
        store.data_mut().player = None;
        Ok((cancel, std::mem::take(&mut store.data_mut().actions)))
    }

    fn reply(&mut self, player: i32, online: bool, event: ClientEvent<'_>) -> Result<Vec<Action>> {
        let Some(client) = &self.client else {
            return Ok(Vec::new());
        };
        let (kind, key, value): (i32, &[u8], &[u8]) = match &event {
            ClientEvent::Pack { id, result } => (*result as i32, id, &[]),
            ClientEvent::Cookie { key, value } => (
                if value.is_some() { 9 } else { 8 },
                key.as_bytes(),
                value.unwrap_or_default(),
            ),
            _ => return Ok(Vec::new()),
        };
        self.store.set_fuel(FUEL)?;
        let ptr = client.buffer.call(&mut self.store, ())? as u32 as usize;
        client.memory.write(&mut self.store, ptr, key)?;
        client
            .memory
            .write(&mut self.store, ptr + key.len(), value)?;
        self.store.data_mut().player = online.then_some(player);
        client.call.call(
            &mut self.store,
            (
                player,
                kind,
                key.len() as i32,
                (key.len() + value.len()) as i32,
            ),
        )?;
        self.store.data_mut().player = None;
        Ok(std::mem::take(&mut self.store.data_mut().actions))
    }

    fn command(&mut self, player: i32, handler: i32) -> Result<Vec<Action>> {
        self.store.set_fuel(FUEL)?;
        self.store.data_mut().player = Some(player);
        self.command
            .as_ref()
            .expect("registered command")
            .call(&mut self.store, (player, handler))?;
        self.store.data_mut().player = None;
        Ok(std::mem::take(&mut self.store.data_mut().actions))
    }
}

fn optional_export<P: wasmtime::WasmParams, R: wasmtime::WasmResults>(
    instance: &Instance,
    store: &mut Store<State>,
    name: &str,
) -> Result<Option<TypedFunc<P, R>>> {
    instance
        .get_export(&mut *store, name)
        .map(|export| {
            export
                .into_func()
                .ok_or_else(|| wasmtime::format_err!("{name} must be a function"))?
                .typed(store)
        })
        .transpose()
}

fn linker(engine: &Engine) -> Result<Linker<State>> {
    let mut linker = Linker::new(engine);
    linker.func_wrap("glowberry", "register_command", register_command)?;
    linker.func_wrap(
        "glowberry",
        "random_f64",
        |mut caller: Caller<'_, State>| caller.data_mut().rng.next_f64(),
    )?;
    linker.func_wrap("glowberry", "teleport", teleport)?;
    linker.func_wrap("glowberry", "send_message", send_message)?;
    linker.func_wrap("glowberry", "client_update", client_update)?;
    Ok(linker)
}

fn guest_text<'a>(
    caller: &'a mut Caller<'_, State>,
    ptr: u32,
    len: u32,
    max_len: usize,
) -> Option<&'a str> {
    let len = len as usize;
    if len > max_len {
        return None;
    }
    let memory = caller.get_export("memory")?.into_memory()?;
    let start = ptr as usize;
    let bytes = memory
        .data(caller.as_context_mut())
        .get(start..start.checked_add(len)?)?;
    std::str::from_utf8(bytes).ok()
}

fn register_command(
    mut caller: Caller<'_, State>,
    ptr: u32,
    len: u32,
    level: u32,
    handler: i32,
) -> i32 {
    let state = caller.data();
    if !state.registering || state.commands.len() == MAX_COMMANDS || level > 4 {
        return 1;
    }
    let Some(name) = guest_text(&mut caller, ptr, len, super::MAX_NAME_BYTES)
        .filter(|name| valid_name(name))
        .map(str::to_owned)
    else {
        return 1;
    };
    let commands = &mut caller.data_mut().commands;
    if commands.iter().any(|entry| entry.name == name) {
        return 1;
    }
    commands.push(Registration {
        name,
        level: level as u8,
        handler,
    });
    0
}

fn teleport(
    mut caller: Caller<'_, State>,
    player: i32,
    x: f64,
    y: f64,
    z: f64,
    feedback: i32,
) -> i32 {
    let state = caller.data_mut();
    let position = [x, y, z];
    if !state.can_queue(player)
        || !super::valid_teleport_position(position)
        || !matches!(feedback, 0 | 1)
    {
        return 1;
    }
    state.actions.push(Action::Teleport {
        position,
        feedback: feedback != 0,
    });
    0
}

fn send_message(mut caller: Caller<'_, State>, player: i32, ptr: u32, len: u32) -> i32 {
    if !caller.data().can_queue(player) {
        return 1;
    }
    let Some(text) = guest_text(&mut caller, ptr, len, MAX_TEXT_BYTES).map(str::to_owned) else {
        return 1;
    };
    caller.data_mut().actions.push(Action::SendMessage(text));
    0
}

#[derive(Default)]
pub(super) struct Dispatch {
    pub actions: Vec<Action>,
    pub cancelled: bool,
    pub unloaded: bool,
}

#[derive(Default)]
pub(in crate::game) struct Host {
    pub(super) plugins: Vec<Plugin>,
}

impl Host {
    pub(super) fn load(dir: &Path) -> Option<Box<Self>> {
        let names = super::discover(dir);
        let mut host: Option<Box<Self>> = None;
        for name in names {
            let engine = host.as_deref().and_then(Self::engine);
            let plugin = cache::prepare(dir, &name, engine).and_then(|module| {
                module
                    .map(|module| Plugin::new(name.clone(), &module))
                    .transpose()
            });
            match plugin {
                Ok(Some(plugin)) => {
                    info!(plugin = name, "loaded plugin");
                    host.get_or_insert_with(Box::default).plugins.push(plugin);
                }
                Ok(None) => {}
                Err(error) => warn!(plugin = name, "could not load plugin: {error:#}"),
            }
        }
        host
    }

    pub(super) fn engine(&self) -> Option<&Engine> {
        self.plugins.first().map(|plugin| plugin.store.engine())
    }

    pub(super) fn subscriptions(&self) -> u8 {
        if self.plugins.iter().any(|plugin| plugin.chat.is_some()) {
            CHAT
        } else {
            0
        }
    }

    pub(super) fn replace(&mut self, name: &str, plugin: Option<Plugin>) -> Result<()> {
        match (
            self.plugins.binary_search_by(|p| p.name.as_str().cmp(name)),
            plugin,
        ) {
            (Ok(index), Some(plugin)) => self.plugins[index] = plugin,
            (Ok(index), None) => {
                self.plugins.remove(index);
            }
            (Err(index), Some(plugin)) if self.plugins.len() < MAX_PLUGINS => {
                self.plugins.insert(index, plugin);
            }
            (Err(_), Some(_)) => bail!("at most {MAX_PLUGINS} plugins can be loaded"),
            (Err(_), None) => bail!("there is no plugin named {name}"),
        }
        Ok(())
    }

    pub(super) fn chat(&mut self, player: i32, text: &str) -> Dispatch {
        let mut result = Dispatch::default();
        self.plugins.retain_mut(|plugin| {
            if result.cancelled || plugin.chat.is_none() {
                return true;
            }
            match plugin.chat(player, text) {
                Ok((cancelled, actions)) => {
                    result.cancelled = cancelled;
                    result.actions.extend(actions);
                    true
                }
                Err(error) => {
                    warn!(
                        plugin = plugin.name,
                        "unloaded plugin after chat trap: {error:#}"
                    );
                    result.unloaded = true;
                    false
                }
            }
        });
        result
    }

    pub(super) fn reply(
        &mut self,
        id: u64,
        player: i32,
        online: bool,
        event: ClientEvent<'_>,
    ) -> Dispatch {
        let Some(slot) = self.plugins.iter().position(|p| p.store.data().id == id) else {
            return Dispatch::default();
        };
        let result = self.plugins[slot].reply(player, online, event);
        self.finish(slot, result)
    }

    pub(super) fn command(&mut self, slot: usize, player: i32, handler: i32) -> Dispatch {
        let result = self.plugins[slot].command(player, handler);
        self.finish(slot, result)
    }

    fn finish(&mut self, slot: usize, result: Result<Vec<Action>>) -> Dispatch {
        let plugin = &mut self.plugins[slot];
        match result {
            Ok(actions) => Dispatch {
                actions,
                ..Dispatch::default()
            },
            Err(error) => {
                warn!(
                    plugin = plugin.name,
                    "unloaded plugin after callback trap: {error:#}"
                );
                self.plugins.remove(slot);
                Dispatch {
                    unloaded: true,
                    ..Dispatch::default()
                }
            }
        }
    }
}

fn client_update(
    mut caller: Caller<'_, State>,
    player: i32,
    kind: u32,
    key: u32,
    key_len: u32,
    value: u32,
    value_len: u32,
) -> i32 {
    if !caller.data().can_queue(player) || key_len > 256 || value_len > 5120 {
        return 1;
    }
    let memory = caller.get_export("memory").and_then(|m| m.into_memory());
    let slice = |ptr: u32, len: u32| {
        if len == 0 {
            return Some(&[][..]);
        }
        memory?
            .data(&caller)
            .get(ptr as usize..(ptr as usize).checked_add(len as usize)?)
    };
    let Some(action) = slice(key, key_len)
        .zip(slice(value, value_len))
        .and_then(|(k, v)| decode_action(kind, k, v))
        .filter(super::super::client::valid)
    else {
        return 1;
    };
    let state = caller.data_mut();
    state.actions.push(Action::Client(state.id, action));
    0
}

fn decode_action(kind: u32, key: &[u8], value: &[u8]) -> Option<ClientAction> {
    let text = || std::str::from_utf8(value).ok();
    let name = || std::str::from_utf8(key).ok().map(str::to_owned);
    Some(match kind {
        0 | 1 => {
            let mut parts = text()?.splitn(3, '\0');
            ClientAction::PushPack {
                id: key.try_into().ok()?,
                url: parts.next()?.into(),
                hash: parts.next()?.into(),
                required: kind == 1,
                prompt: parts.next().map(str::to_owned),
            }
        }
        2 if value.is_empty() => ClientAction::RemovePack(if key.is_empty() {
            None
        } else {
            Some(key.try_into().ok()?)
        }),
        3 => ClientAction::StoreCookie {
            key: name()?,
            value: value.to_vec(),
        },
        4 if value.is_empty() => ClientAction::RequestCookie(name()?),
        5 if key.is_empty() => {
            let mut entries = Vec::new();
            let mut rest = text()?;
            while !rest.is_empty() {
                if entries.len() == 32 {
                    return None;
                }
                let (key, next) = rest.split_once('\0')?;
                let (val, next) = next.split_once('\0')?;
                entries.push((key.into(), val.into()));
                rest = next;
            }
            ClientAction::ReportDetails(entries)
        }
        6 if key.is_empty() && value.is_empty() => ClientAction::Reconfigure,
        _ => return None,
    })
}
