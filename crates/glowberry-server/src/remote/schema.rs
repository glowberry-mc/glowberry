//! The shapes of the management API's values. One description checks what
//! clients send and answers `rpc.discover`.

use serde_json::{Map, Value, json};

/// The kind of value a parameter or a result holds.
#[derive(Clone, Copy)]
pub(crate) enum Shape {
    Bool,
    /// A 32-bit integer.
    Int,
    Number,
    Text,
    Id,
    /// A date and time with an offset, as RFC 3339 writes it.
    Time,
    /// A game rule's value, whose type depends on the rule.
    RuleValue,
    /// One of a few names. Shared ones have a name of their own.
    Name(Option<&'static str>, &'static [&'static str]),
    List(&'static Shape),
    Object(&'static Object),
}

pub(crate) struct Object {
    pub name: &'static str,
    pub fields: &'static [Field],
}

pub(crate) struct Field {
    pub name: &'static str,
    pub shape: Shape,
    pub required: bool,
}

pub(crate) const fn required(name: &'static str, shape: Shape) -> Field {
    Field {
        name,
        shape,
        required: true,
    }
}

pub(crate) const fn optional(name: &'static str, shape: Shape) -> Field {
    Field {
        name,
        shape,
        required: false,
    }
}

impl Shape {
    /// Explains what is wrong with a value a client sent. Fields the shape
    /// doesn't know are ignored, as in vanilla.
    pub fn check(self, value: &Value) -> Result<(), String> {
        let expect = |right, kind| {
            if right {
                Ok(())
            } else {
                Err(format!("Not a {kind}: {value}"))
            }
        };
        match self {
            Self::Bool => expect(value.is_boolean(), "boolean"),
            Self::Int => {
                expect(value.is_number(), "number")?;
                let number = value.as_f64().unwrap_or(f64::NAN);
                let fits = (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&number);
                expect(fits, "32-bit number")
            }
            Self::Number => expect(value.is_number(), "number"),
            Self::Text => expect(value.is_string(), "string"),
            Self::Id => {
                expect(value.is_string(), "string")?;
                // Only the form with dashes, as in vanilla.
                let id = value.as_str().unwrap();
                if id.len() == 36 && uuid::Uuid::parse_str(id).is_ok() {
                    Ok(())
                } else {
                    Err(format!("Invalid UUID {id}: Invalid UUID string: {id}"))
                }
            }
            Self::Time => {
                expect(value.is_string(), "string")?;
                expect(time(value).is_some(), "date and time")
            }
            Self::RuleValue if value.is_boolean() => Ok(()),
            Self::RuleValue => Self::Int.check(value),
            Self::Name(_, names) => {
                expect(value.is_string(), "string")?;
                if names.iter().any(|name| *value == **name) {
                    Ok(())
                } else {
                    Err(format!("Unknown element name: {}", value.as_str().unwrap()))
                }
            }
            Self::List(item) => {
                let Some(items) = value.as_array() else {
                    return Err(format!("Not a json array: {value}"));
                };
                items.iter().try_for_each(|value| item.check(value))
            }
            Self::Object(object) => {
                let Some(fields) = value.as_object() else {
                    return Err(format!("Not a JSON object: {value}"));
                };
                for field in object.fields {
                    match fields.get(field.name) {
                        Some(value) => field.shape.check(value)?,
                        None if field.required => {
                            return Err(format!("No key {} in {value}", field.name));
                        }
                        None => {}
                    }
                }
                Ok(())
            }
        }
    }

    /// Describes the shape, adding any named ones it uses to `shared`.
    pub fn describe(self, shared: &mut Map<String, Value>) -> Value {
        let reference = |name| json!({ "$ref": format!("#/components/schemas/{name}") });
        match self {
            Self::Bool => json!({ "type": "boolean" }),
            Self::Int => json!({ "type": "integer" }),
            Self::Number => json!({ "type": "number" }),
            Self::Text | Self::Id | Self::Time => json!({ "type": "string" }),
            Self::RuleValue => json!({ "type": ["boolean", "integer"] }),
            Self::Name(name, names) => {
                let shape = json!({ "type": "string", "enum": names });
                let Some(name) = name else {
                    return shape;
                };
                shared.insert(name.into(), shape);
                reference(name)
            }
            Self::List(item) => json!({ "type": "array", "items": item.describe(shared) }),
            Self::Object(object) => {
                if !shared.contains_key(object.name) {
                    let fields: Map<_, _> = object
                        .fields
                        .iter()
                        .map(|field| (field.name.into(), field.shape.describe(shared)))
                        .collect();
                    let shape = json!({ "type": "object", "properties": fields });
                    shared.insert(object.name.into(), shape);
                }
                reference(object.name)
            }
        }
    }
}

/// Seconds since 1970.
pub(crate) fn time(value: &Value) -> Option<i64> {
    use time::{OffsetDateTime, format_description::well_known::Rfc3339};
    let time = OffsetDateTime::parse(value.as_str()?, &Rfc3339).ok()?;
    Some(time.unix_timestamp())
}

/// Checked by [`Shape::Int`] already. Drops any fraction, as in vanilla.
pub(crate) fn int(value: &Value) -> i32 {
    value.as_f64().unwrap_or_default() as i32
}
