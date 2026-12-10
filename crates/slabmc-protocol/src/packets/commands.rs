//! The flattened command graph and the server side of tab completion.

use bytes::{BufMut, BytesMut};
use slabmc_data::{StaticRegistry, packets::play::clientbound};

use crate::{Clientbound, Text, WriteExt};

#[derive(Clone, Copy)]
pub enum CommandArgument {
    Bool,
    Float {
        min: Option<f32>,
        max: Option<f32>,
    },
    Integer {
        min: Option<i32>,
        max: Option<i32>,
    },
    Word,
    GreedyString,
    Entity {
        single: bool,
        players_only: bool,
    },
    GameProfile,
    BlockPos,
    Vec3,
    BlockState,
    BlockPredicate,
    Component,
    Message,
    Particle,
    Rotation,
    Resource(&'static str),
    /// A key in a registry the client may not have, such as recipes.
    ResourceKey(&'static str),
    NbtCompound,
    EntityAnchor,
    Time {
        min: i32,
    },
    GameMode,
    ItemStack,
    Dimension,
}

impl CommandArgument {
    fn write(self, out: &mut BytesMut) {
        // 26.4: Port the argument identifiers and suggestion codecs.
        let name = match self {
            Self::Bool => "brigadier:bool",
            Self::Float { .. } => "brigadier:float",
            Self::Integer { .. } => "brigadier:integer",
            Self::Word | Self::GreedyString => "brigadier:string",
            Self::Entity { .. } => "minecraft:entity",
            Self::GameProfile => "minecraft:game_profile",
            Self::BlockPos => "minecraft:block_pos",
            Self::Vec3 => "minecraft:vec3",
            Self::BlockState => "minecraft:block_state",
            Self::BlockPredicate => "minecraft:block_predicate",
            Self::Component => "minecraft:component",
            Self::Message => "minecraft:message",
            Self::Particle => "minecraft:particle",
            Self::Rotation => "minecraft:rotation",
            Self::Resource(_) => "minecraft:resource",
            Self::ResourceKey(_) => "minecraft:resource_key",
            Self::NbtCompound => "minecraft:nbt_compound_tag",
            Self::EntityAnchor => "minecraft:entity_anchor",
            Self::Time { .. } => "minecraft:time",
            Self::GameMode => "minecraft:gamemode",
            Self::ItemStack => "minecraft:item_stack",
            Self::Dimension => "minecraft:dimension",
        };
        let id = StaticRegistry::get("minecraft:command_argument_type")
            .and_then(|registry| registry.id_of(name))
            .expect("vanilla command argument type");
        out.put_varint(id as i32);
        match self {
            Self::Float { min, max } => {
                out.put_u8(u8::from(min.is_some()) | (u8::from(max.is_some()) << 1));
                if let Some(min) = min {
                    out.put_f32(min);
                }
                if let Some(max) = max {
                    out.put_f32(max);
                }
            }
            Self::Integer { min, max } => {
                out.put_u8(u8::from(min.is_some()) | (u8::from(max.is_some()) << 1));
                if let Some(min) = min {
                    out.put_i32(min);
                }
                if let Some(max) = max {
                    out.put_i32(max);
                }
            }
            Self::Word => out.put_varint(0),
            Self::GreedyString => out.put_varint(2),
            Self::Entity {
                single,
                players_only,
            } => {
                out.put_u8(u8::from(single) | (u8::from(players_only) << 1));
            }
            Self::Time { min } => out.put_i32(min),
            Self::Resource(registry) | Self::ResourceKey(registry) => out.put_string(registry),
            _ => {}
        }
    }
}

#[derive(Clone, Copy)]
pub enum NodeKind<Name> {
    Root,
    Literal(Name),
    Argument(&'static str, CommandArgument),
}

pub struct CommandNode<'a> {
    pub kind: NodeKind<&'a str>,
    pub children: Vec<usize>,
    pub redirect: Option<usize>,
    pub executable: bool,
    pub restricted: bool,
    pub asks_server: bool,
}

pub struct DeclareCommands<'a> {
    pub nodes: &'a [CommandNode<'a>],
    pub root: usize,
}

impl Clientbound for DeclareCommands<'_> {
    const ID: i32 = clientbound::COMMANDS;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.nodes.len() as i32);
        for node in self.nodes {
            let kind = match node.kind {
                NodeKind::Root => 0,
                NodeKind::Literal(_) => 1,
                NodeKind::Argument(..) => 2,
            };
            let flags = kind
                | (u8::from(node.executable) << 2)
                | (u8::from(node.redirect.is_some()) << 3)
                | (u8::from(node.asks_server) << 4)
                | (u8::from(node.restricted) << 5);
            out.put_u8(flags);
            out.put_varint(node.children.len() as i32);
            for &child in &node.children {
                out.put_varint(child as i32);
            }
            if let Some(redirect) = node.redirect {
                out.put_varint(redirect as i32);
            }
            match node.kind {
                NodeKind::Root => {}
                NodeKind::Literal(name) => out.put_string(name),
                NodeKind::Argument(name, argument) => {
                    out.put_string(name);
                    argument.write(out);
                    if node.asks_server {
                        out.put_string("minecraft:ask_server");
                    }
                }
            }
        }
        out.put_varint(self.root as i32);
    }
}

pub struct Suggestion {
    pub text: String,
    pub tooltip: Option<Text>,
}

pub struct CommandSuggestions<'a> {
    pub id: i32,
    /// Range in UTF-16 code units, including any leading slash.
    pub start: i32,
    pub length: i32,
    pub suggestions: &'a [Suggestion],
}

impl Clientbound for CommandSuggestions<'_> {
    const ID: i32 = clientbound::COMMAND_SUGGESTIONS;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.id);
        out.put_varint(self.start);
        out.put_varint(self.length);
        out.put_varint(self.suggestions.len() as i32);
        for suggestion in self.suggestions {
            out.put_string(&suggestion.text);
            out.put_bool(suggestion.tooltip.is_some());
            if let Some(tooltip) = &suggestion.tooltip {
                tooltip.to_nbt().write_network(out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(packet: &impl Clientbound) -> String {
        let mut out = BytesMut::new();
        packet.write(&mut out);
        use std::fmt::Write;
        out.iter().fold(String::new(), |mut hex, byte| {
            write!(hex, "{byte:02x}").unwrap();
            hex
        })
    }

    // These payloads came from vanilla 26.3's packet codecs.
    #[test]
    fn command_graph_matches_vanilla() {
        use NodeKind::{Argument, Literal, Root};
        let nodes = [
            (Root, vec![1, 2], None, false, false, false),
            (Literal("msg"), vec![3], None, false, true, false),
            (Literal("tell"), vec![], Some(1), false, false, false),
            (
                Argument(
                    "targets",
                    CommandArgument::Entity {
                        single: false,
                        players_only: true,
                    },
                ),
                vec![4],
                None,
                false,
                false,
                true,
            ),
            (
                Argument("message", CommandArgument::Message),
                vec![],
                None,
                true,
                false,
                false,
            ),
        ]
        .map(
            |(kind, children, redirect, executable, restricted, asks_server)| CommandNode {
                kind,
                children,
                redirect,
                executable,
                restricted,
                asks_server,
            },
        );
        assert_eq!(
            payload(&DeclareCommands {
                nodes: &nodes,
                root: 0
            }),
            concat!(
                "0500020102210103036d73670900010474656c6c",
                "12010407746172676574730602146d696e6563726166743a61736b5f736572766572",
                "0600076d6573736167651400",
            )
        );
    }

    #[test]
    fn suggestions_match_vanilla() {
        let suggestions = [
            Suggestion {
                text: "@a".into(),
                tooltip: Some(Text::translate("argument.entity.selector.allPlayers", [])),
            },
            Suggestion {
                text: "Alice".into(),
                tooltip: None,
            },
        ];
        assert_eq!(
            payload(&CommandSuggestions {
                id: 23,
                start: 5,
                length: 1,
                suggestions: &suggestions
            }),
            concat!(
                "17050102024061010a0800097472616e736c6174650023",
                "617267756d656e742e656e746974792e73656c6563746f722e616c6c506c61796572730005416c69636500"
            )
        );
    }

    #[test]
    fn word_and_game_profile_arguments_match_vanilla_wire_format() {
        use NodeKind::{Argument, Literal, Root};
        // brigadier:string (id 5) with SingleWord (0), minecraft:game_profile (id 7).
        let nodes = [
            CommandNode {
                kind: Root,
                children: vec![1, 2],
                redirect: None,
                executable: false,
                restricted: false,
                asks_server: false,
            },
            CommandNode {
                kind: Literal("op"),
                children: vec![3],
                redirect: None,
                executable: false,
                restricted: true,
                asks_server: false,
            },
            CommandNode {
                kind: Literal("pardon-ip"),
                children: vec![4],
                redirect: None,
                executable: false,
                restricted: true,
                asks_server: false,
            },
            CommandNode {
                kind: Argument("targets", CommandArgument::GameProfile),
                children: vec![],
                redirect: None,
                executable: true,
                restricted: false,
                asks_server: false,
            },
            CommandNode {
                kind: Argument("target", CommandArgument::Word),
                children: vec![],
                redirect: None,
                executable: true,
                restricted: false,
                asks_server: false,
            },
        ];
        assert_eq!(
            payload(&DeclareCommands {
                nodes: &nodes,
                root: 0,
            }),
            concat!(
                "05",
                "00020102",
                "210103026f70",
                "21010409706172646f6e2d6970",
                "0600077461726765747307",
                "0600067461726765740500",
                "00",
            )
        );
    }

    #[test]
    fn world_command_arguments_match_vanilla_wire_format() {
        use NodeKind::{Argument, Literal, Root};
        // block_pos (8), block_state (12), time (43) with min=0, integer (3) with min=1 (flags=1).
        let nodes = [
            CommandNode {
                kind: Root,
                children: vec![1],
                redirect: None,
                executable: false,
                restricted: false,
                asks_server: false,
            },
            CommandNode {
                kind: Literal("t"),
                children: vec![2, 3, 4, 5],
                redirect: None,
                executable: false,
                restricted: false,
                asks_server: false,
            },
            CommandNode {
                kind: Argument("p", CommandArgument::BlockPos),
                children: vec![],
                redirect: None,
                executable: true,
                restricted: false,
                asks_server: false,
            },
            CommandNode {
                kind: Argument("b", CommandArgument::BlockState),
                children: vec![],
                redirect: None,
                executable: true,
                restricted: false,
                asks_server: false,
            },
            CommandNode {
                kind: Argument("d", CommandArgument::Time { min: 1 }),
                children: vec![],
                redirect: None,
                executable: true,
                restricted: false,
                asks_server: false,
            },
            CommandNode {
                kind: Argument(
                    "n",
                    CommandArgument::Integer {
                        min: Some(1),
                        max: None,
                    },
                ),
                children: vec![],
                redirect: None,
                executable: true,
                restricted: false,
                asks_server: false,
            },
        ];
        assert_eq!(
            payload(&DeclareCommands {
                nodes: &nodes,
                root: 0,
            }),
            concat!(
                "06",
                "000101",
                "0104020304050174",
                "0600017008",
                "060001620c",
                "060001642b00000001",
                "0600016e030100000001",
                "00",
            )
        );
    }
}
