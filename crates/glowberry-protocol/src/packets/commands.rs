//! The flattened command graph and the server side of tab completion.

use bytes::{BufMut, BytesMut};
use glowberry_data::{StaticRegistry, packets::play::clientbound};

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
    QuotedString,
    GreedyString,
    Entity {
        single: bool,
        players_only: bool,
    },
    Objective,
    Criteria,
    Operation,
    ScoreboardSlot,
    Team,
    TeamColor,
    HexColor,
    Style,
    ScoreHolder {
        multiple: bool,
    },
    GameProfile,
    Uuid,
    BlockPos,
    Vec3 {
        auto_center: bool,
    },
    BlockState,
    BlockPredicate,
    Component,
    Message,
    Particle,
    Rotation,
    ResourceId,
    Resource(&'static str),
    NbtCompound,
    NbtTag,
    EntityAnchor,
    SwingAnimation,
    Time {
        min: i32,
    },
    GameMode,
    ItemStack,
    Swizzle,
    Heightmap,
    /// An entry of this registry, or a tag of them after a `#`.
    ResourceOrTag(&'static str),
    ResourceSelector(&'static str),
    /// A loot table that rolls with what is known in this context.
    LootTable(&'static str),
    LootModifier,
    LootPredicate,
    /// A number to work out, with what is known while doing so.
    Provider {
        float: bool,
        context: &'static str,
    },
    Function,
    FloatRange,
    IntRange,
    NbtPath,
    ItemSlot,
    SlotSource,
    ItemPredicate,
    Double,
    BoundedDouble {
        min: f64,
        max: f64,
    },
    Vec2,
    ColumnPos,
    Dimension,
    Dialog,
    /// A configured feature's id, or one written out.
    Feature,
    TemplateRotation,
    TemplateMirror,
}

impl CommandArgument {
    fn write(self, out: &mut BytesMut) {
        let name = match self {
            Self::Bool => "minecraft:bool",
            Self::Float { .. } => "minecraft:float",
            Self::Integer { .. } => "minecraft:integer",
            Self::Word => "minecraft:word",
            Self::QuotedString => "minecraft:quoted_string",
            Self::GreedyString => "minecraft:greedy_string",
            Self::Entity { .. } => "minecraft:entity",
            Self::Objective => "minecraft:objective",
            Self::Criteria => "minecraft:objective_criteria",
            Self::Operation => "minecraft:operation",
            Self::ScoreboardSlot => "minecraft:scoreboard_slot",
            Self::Team => "minecraft:team",
            Self::TeamColor => "minecraft:team_color",
            Self::HexColor => "minecraft:hex_color",
            Self::Style => "minecraft:style",
            Self::ScoreHolder { .. } => "minecraft:score_holder",
            Self::GameProfile => "minecraft:game_profile",
            Self::Uuid => "minecraft:uuid",
            Self::BlockPos => "minecraft:block_pos",
            Self::Vec3 { .. } => "minecraft:vec3",
            Self::BlockState => "minecraft:block_state",
            Self::BlockPredicate => "minecraft:block_predicate",
            Self::Component => "minecraft:component",
            Self::Message => "minecraft:message",
            Self::Particle => "minecraft:particle",
            Self::Rotation => "minecraft:rotation",
            Self::ResourceId => "minecraft:resource_location",
            Self::Resource(_) => "minecraft:resource",
            Self::NbtCompound => "minecraft:nbt_compound_tag",
            Self::NbtTag => "minecraft:nbt_tag",
            Self::EntityAnchor => "minecraft:entity_anchor",
            Self::SwingAnimation => "minecraft:swing_animation",
            Self::Time { .. } => "minecraft:time",
            Self::GameMode => "minecraft:gamemode",
            Self::ItemStack => "minecraft:item_stack",
            Self::Swizzle => "minecraft:swizzle",
            Self::Heightmap => "minecraft:heightmap",
            Self::ResourceSelector(_) => "minecraft:resource_selector",
            Self::ResourceOrTag(_) => "minecraft:resource_or_tag",
            Self::LootTable(_) => "minecraft:loot_table",
            Self::LootModifier => "minecraft:loot_modifier",
            Self::LootPredicate => "minecraft:loot_predicate",
            Self::Provider { float: true, .. } => "minecraft:context_float_provider",
            Self::Provider { float: false, .. } => "minecraft:context_int_provider",
            Self::Function => "minecraft:function",
            Self::FloatRange => "minecraft:float_range",
            Self::IntRange => "minecraft:int_range",
            Self::NbtPath => "minecraft:nbt_path",
            Self::ItemSlot => "minecraft:item_slot",
            Self::SlotSource => "minecraft:slot_source",
            Self::ItemPredicate => "minecraft:item_predicate",
            Self::Double | Self::BoundedDouble { .. } => "minecraft:double",
            Self::Vec2 => "minecraft:vec2",
            Self::ColumnPos => "minecraft:column_pos",
            Self::Dimension => "minecraft:dimension",
            Self::Dialog => "minecraft:dialog",
            Self::Feature => "minecraft:feature",
            Self::TemplateRotation => "minecraft:template_rotation",
            Self::TemplateMirror => "minecraft:template_mirror",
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
            Self::Entity {
                single,
                players_only,
            } => {
                out.put_u8(u8::from(single) | (u8::from(players_only) << 1));
            }
            Self::ScoreHolder { multiple } => out.put_bool(multiple),
            Self::Vec3 { auto_center } => out.put_bool(auto_center),
            Self::Time { min } => {
                out.put_bool(min != i32::MIN);
                if min != i32::MIN {
                    out.put_i32(min);
                }
            }
            Self::Double => out.put_u8(0),
            Self::BoundedDouble { min, max } => {
                out.put_u8(3);
                out.put_f64(min);
                out.put_f64(max);
            }
            Self::Vec2 => out.put_bool(true),
            Self::LootTable(_)
            | Self::LootModifier
            | Self::LootPredicate
            | Self::SlotSource
            | Self::Provider { .. } => {
                let key = match self {
                    Self::LootTable(context) => context,
                    Self::LootModifier => "minecraft:command_modifier",
                    Self::SlotSource => "minecraft:command_slot_source",
                    Self::Provider { context, .. } => context,
                    _ => "minecraft:command_predicate",
                };
                let id = StaticRegistry::get("minecraft:context_key_set")
                    .and_then(|registry| registry.id_of(key))
                    .expect("command context");
                out.put_varint(id as i32);
            }
            Self::Resource(registry)
            | Self::ResourceOrTag(registry)
            | Self::ResourceSelector(registry) => {
                out.put_string(registry);
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy)]
pub enum NodeKind<Name> {
    Root,
    Literal(Name),
    Argument(Name, CommandArgument),
}

/// The client's source for completions on an argument node.
#[derive(Clone, Copy)]
pub enum SuggestionProvider<'a> {
    AskServer,
    AvailableSounds,
    SummonableEntities,
    PostEffects,
    Literal(&'a [&'a str]),
}

impl SuggestionProvider<'_> {
    fn write(self, out: &mut BytesMut) {
        let name = match self {
            Self::AskServer => "minecraft:ask_server",
            Self::AvailableSounds => "minecraft:available_sounds",
            Self::SummonableEntities => "minecraft:summonable_entities",
            Self::PostEffects => "minecraft:post_effects",
            Self::Literal(_) => "minecraft:literal",
        };
        let id = StaticRegistry::get("minecraft:command_suggestion_type")
            .and_then(|registry| registry.id_of(name))
            .expect("vanilla command suggestion type");
        out.put_varint(id as i32);
        if let Self::Literal(values) = self {
            out.put_varint(values.len() as i32);
            for value in values {
                out.put_string(value);
            }
        }
    }
}

pub struct CommandNode<'a> {
    pub kind: NodeKind<&'a str>,
    pub children: Vec<usize>,
    pub redirect: Option<usize>,
    pub executable: bool,
    pub restricted: bool,
    pub suggestions: Option<SuggestionProvider<'a>>,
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
                | (u8::from(node.suggestions.is_some()) << 4)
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
                    if let Some(suggestions) = node.suggestions {
                        suggestions.write(out);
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

    // These payloads came from vanilla 26.4's packet codecs.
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
                suggestions: asks_server.then_some(SuggestionProvider::AskServer),
            },
        );
        assert_eq!(
            payload(&DeclareCommands {
                nodes: &nodes,
                root: 0
            }),
            "0500020102210103036d73670900010474656c6c12010407746172676574730c02000600076d6573736167652100"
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
        let nodes = [
            CommandNode {
                kind: Root,
                children: vec![1, 2],
                redirect: None,
                executable: false,
                restricted: false,
                suggestions: None,
            },
            CommandNode {
                kind: Literal("op"),
                children: vec![3],
                redirect: None,
                executable: false,
                restricted: true,
                suggestions: None,
            },
            CommandNode {
                kind: Literal("pardon-ip"),
                children: vec![4],
                redirect: None,
                executable: false,
                restricted: true,
                suggestions: None,
            },
            CommandNode {
                kind: Argument("targets", CommandArgument::GameProfile),
                children: vec![],
                redirect: None,
                executable: true,
                restricted: false,
                suggestions: None,
            },
            CommandNode {
                kind: Argument("target", CommandArgument::Word),
                children: vec![],
                redirect: None,
                executable: true,
                restricted: false,
                suggestions: None,
            },
        ];
        assert_eq!(
            payload(&DeclareCommands {
                nodes: &nodes,
                root: 0,
            }),
            "0500020102210103026f7021010409706172646f6e2d697006000774617267657473120600067461726765743e00"
        );
    }

    #[test]
    fn world_command_arguments_match_vanilla_wire_format() {
        use NodeKind::{Argument, Literal, Root};
        let nodes = [
            CommandNode {
                kind: Root,
                children: vec![1],
                redirect: None,
                executable: false,
                restricted: false,
                suggestions: None,
            },
            CommandNode {
                kind: Literal("t"),
                children: vec![2, 3, 4, 5],
                redirect: None,
                executable: false,
                restricted: false,
                suggestions: None,
            },
            CommandNode {
                kind: Argument("p", CommandArgument::BlockPos),
                children: vec![],
                redirect: None,
                executable: true,
                restricted: false,
                suggestions: None,
            },
            CommandNode {
                kind: Argument("b", CommandArgument::BlockState),
                children: vec![],
                redirect: None,
                executable: true,
                restricted: false,
                suggestions: None,
            },
            CommandNode {
                kind: Argument("d", CommandArgument::Time { min: 1 }),
                children: vec![],
                redirect: None,
                executable: true,
                restricted: false,
                suggestions: None,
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
                suggestions: None,
            },
        ];
        assert_eq!(
            payload(&DeclareCommands {
                nodes: &nodes,
                root: 0,
            }),
            "06000101010402030405017406000170010600016203060001643a01000000010600016e18010000000100"
        );
    }
}
