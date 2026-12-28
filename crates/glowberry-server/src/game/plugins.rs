//! Connects the sandbox to the command graph and the game thread's fire sites.

mod cache;
mod host;
#[cfg(test)]
mod tests;

use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
};

use glowberry_protocol::Text;
use tracing::{info, warn};
use wasmtime::Module;

use super::{
    Game,
    commands::{
        display_name, feedback, system, teleport_location_response, valid_teleport_position,
    },
};

use host::{Action, Dispatch, MAX_PLUGINS, Plugin};
pub(super) use host::{CHAT, Host};

const DIRECTORY: &str = "plugins";
const MAX_NAME_BYTES: usize = 32;

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
        })
}

fn discover(dir: &Path) -> Vec<String> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Vec::new(),
        Err(error) => {
            warn!("could not list plugins: {error}");
            return Vec::new();
        }
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                warn!("could not list plugin: {error}");
                continue;
            }
        };
        if entry.file_type().is_ok_and(|kind| kind.is_file())
            && let Some(name) = entry
                .file_name()
                .to_str()
                .and_then(|file| file.strip_suffix(".wasm"))
        {
            if valid_name(name) {
                names.push(name.to_owned());
            } else {
                warn!(plugin = name, "ignoring invalid plugin name");
            }
        }
    }
    names.sort_unstable();
    if names.len() > MAX_PLUGINS {
        warn!("only the first {MAX_PLUGINS} plugins by file name will be loaded");
        names.truncate(MAX_PLUGINS);
    }
    names
}

pub(super) struct Reload {
    name: String,
    player: i32,
    result: Receiver<wasmtime::Result<Option<Module>>>,
}

impl Reload {
    fn start(
        dir: PathBuf,
        name: String,
        player: i32,
        engine: Option<wasmtime::Engine>,
    ) -> std::io::Result<Box<Self>> {
        let (send, result) = mpsc::channel();
        let plugin = name.clone();
        // Compilation and cache I/O must leave the tick thread free.
        std::thread::Builder::new()
            .name("plugin reload".into())
            .spawn(move || {
                let _ = send.send(cache::prepare(&dir, &plugin, engine.as_ref()));
            })?;
        Ok(Box::new(Self {
            name,
            player,
            result,
        }))
    }
}

impl Game {
    pub(super) fn load_plugins(&mut self) {
        self.plugins = Host::load(Path::new(DIRECTORY));
        if self.plugins.is_some() {
            self.sync_plugins();
        }
    }

    fn sync_plugins(&mut self) {
        if self
            .plugins
            .as_ref()
            .is_some_and(|host| host.plugins.is_empty())
        {
            self.plugins = None;
        }
        self.plugin_events = self.plugins.as_ref().map_or(0, |host| host.subscriptions());
        let commands = self.plugins.iter().flat_map(|host| {
            host.plugins.iter().enumerate().flat_map(|(slot, plugin)| {
                plugin.commands.iter().flat_map(move |command| {
                    [
                        command.name.clone(),
                        format!("{}:{}", plugin.name, command.name),
                    ]
                    .into_iter()
                    .map(move |name| (slot, name, command.level, command.handler))
                })
            })
        });
        self.commands.register_plugins(commands);
        for player in &self.players {
            self.commands.send_tree(&self.shared, player);
        }
    }

    pub(super) fn plugin_command(&mut self, source: usize, slot: usize, handler: i32) {
        let player = self.players[source].entity_id;
        let result = self
            .plugins
            .as_mut()
            .expect("registered plugin")
            .command(slot, player, handler);
        if result.unloaded {
            system(
                &self.players[source],
                Text::plain("The plugin command failed."),
            );
        }
        self.finish_plugin_event(source, result);
    }

    pub(super) fn plugin_chat(&mut self, source: usize, message: &str) {
        let player = self.players[source].entity_id;
        let result = self
            .plugins
            .as_mut()
            .expect("chat subscription")
            .chat(player, message);
        if !result.cancelled {
            self.relay_chat(source, message);
        }
        self.finish_plugin_event(source, result);
    }

    pub(super) fn failed_plugin_reply(
        &mut self,
        entity: i32,
        id: u64,
        event: glowberry_mod_api::ClientEvent<'_>,
    ) {
        if let Some(host) = self.plugins.as_mut()
            && host.reply(id, entity, false, event).unloaded
        {
            self.sync_plugins();
        }
    }

    pub(super) fn plugin_reply(
        &mut self,
        source: usize,
        id: u64,
        event: glowberry_mod_api::ClientEvent<'_>,
    ) {
        if let Some(host) = self.plugins.as_mut() {
            let result = host.reply(id, self.players[source].entity_id, true, event);
            self.finish_plugin_event(source, result);
        }
    }

    fn finish_plugin_event(&mut self, source: usize, result: Dispatch) {
        for action in result.actions {
            match action {
                Action::Teleport {
                    position,
                    feedback: show,
                } => {
                    let player = &self.players[source];
                    let rotation = [player.yaw, player.pitch];
                    self.teleport_player(
                        source,
                        position,
                        rotation,
                        [false, false, false, true, true],
                    );
                    if show {
                        let who = display_name(self.world.board(), &self.players[source]).into();
                        feedback(
                            self,
                            source,
                            teleport_location_response(true, who, position),
                        );
                    }
                }
                Action::Client(id, action) => {
                    self.client_action(source, super::client::Owner::Plugin(id), action);
                }
                Action::SendMessage(text) => system(&self.players[source], Text::plain(text)),
            }
        }
        if result.unloaded {
            self.sync_plugins();
        }
    }

    pub(super) fn reload_plugin(&mut self, source: usize, name: &str) {
        let player = &self.players[source];
        if !valid_name(name) {
            system(player, Text::plain("Invalid plugin name."));
            return;
        }
        if self.plugin_reload.is_some() {
            system(
                player,
                Text::plain("A plugin reload is already in progress."),
            );
            return;
        }
        let engine = self
            .plugins
            .as_ref()
            .and_then(|host| host.engine())
            .cloned();
        match Reload::start(DIRECTORY.into(), name.to_owned(), player.entity_id, engine) {
            Ok(reload) => {
                self.plugin_reload = Some(reload);
                system(player, Text::plain(format!("Reloading plugin {name}.")));
            }
            Err(error) => {
                warn!(plugin = name, "could not start reload: {error}");
                system(
                    player,
                    Text::plain(format!("Could not start reload of plugin {name}.")),
                );
            }
        }
    }

    pub(super) fn finish_plugin_reload(&mut self) {
        let pending = self.plugin_reload.as_ref().expect("pending reload");
        let result = match pending.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(wasmtime::format_err!("reload worker stopped")),
        };
        let Reload { name, player, .. } = *self.plugin_reload.take().unwrap();
        let result = result.and_then(|module| {
            let plugin = module
                .map(|module| Plugin::new(name.clone(), &module))
                .transpose()?;
            let unloaded = plugin.is_none();
            match &mut self.plugins {
                Some(host) => host.replace(&name, plugin)?,
                None => {
                    let mut host = Box::<Host>::default();
                    host.replace(&name, plugin)?;
                    self.plugins = Some(host);
                }
            }
            Ok(unloaded)
        });
        let message = match result {
            Ok(unloaded) => {
                self.sync_plugins();
                let action = if unloaded { "Unloaded" } else { "Loaded" };
                info!(plugin = name, "{action} plugin");
                format!("{action} plugin {name}.")
            }
            Err(error) => {
                warn!(plugin = name, "could not reload plugin: {error:#}");
                format!("Could not reload plugin {name}. See the server log.")
            }
        };
        if let Some(player) = self.players.iter().find(|entry| entry.entity_id == player) {
            system(player, Text::plain(message));
        }
    }
}
