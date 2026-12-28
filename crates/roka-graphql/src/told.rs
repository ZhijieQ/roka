//! What there is to ask for, asked as a question itself (introspection), and written as such things are written (SDL).

use std::fmt::Write as _;

use serde_json::{Map, Value, json};

use crate::{
    plan::Planning,
    question::{Field as Named, Said, Selected},
    schema::{Argument, Field, Is, Of, Schema, Type},
    wrong::Wrong,
};

/// So many fields one answer about the types has at most: what is asked of a type is asked of all it leads to.
pub const MOST: usize = 1_000_000;

#[derive(Clone, Copy)]
enum About<'s> {
    All,
    Type(&'s Of),
    Named(Type),
    Field(&'s Field),
    Argument(&'s Argument),
    Word(&'s str),
    /// `@include` or `@skip`, and the one thing it takes.
    Directive(&'static str),
    Condition,
}

/// What stands in a field of these.
enum Stands<'s> {
    Value(Value),
    One(About<'s>),
    Each(Vec<About<'s>>),
}

/// The answer to `__schema` or `__type(name: …)`.
pub fn tell<'a>(planning: &mut Planning<'_, 'a>, fields: &[&Named<'a>]) -> Result<Value, Wrong> {
    let Some(first) = fields.first() else {
        return Ok(Value::Null);
    };
    let about = match (first.name, first.arguments.as_slice()) {
        ("__type", [("name", said)]) => {
            let name = match said {
                Said::Text(name) => Some(name.as_str()),
                Said::Variable(name) => planning.given(name).and_then(Value::as_str),
                Said::Number(_)
                | Said::Bool(_)
                | Said::Null
                | Said::Word(_)
                | Said::List(_)
                | Said::Object(_) => None,
            };
            let name =
                name.ok_or_else(|| Wrong::at(first.at, "__type takes the name of a type"))?;
            match planning.schema.called(name) {
                Some(of) => About::Named(of),
                None => return Ok(Value::Null),
            }
        }
        ("__schema", []) => About::All,
        _ => {
            let why = "__type takes the name of a type, and __schema takes nothing";
            return Err(Wrong::at(first.at, why));
        }
    };
    object(planning, about, fields)
}

fn object<'p, 'a>(
    planning: &mut Planning<'p, 'a>,
    about: About<'p>,
    fields: &[&Named<'a>],
) -> Result<Value, Wrong> {
    let selections: Vec<&Vec<Selected<'a>>> = fields.iter().map(|one| &one.selection).collect();
    let mut object = Map::new();
    for (key, fields) in planning.collected(about.name(), selections)? {
        let Some(first) = fields.first() else {
            continue;
        };
        let value = match about.field(planning.schema, first)? {
            Stands::Value(value) => value,
            Stands::One(one) => self::object(planning, one, &fields)?,
            Stands::Each(all) => {
                let each = all
                    .into_iter()
                    .map(|one| self::object(planning, one, &fields));
                Value::Array(each.collect::<Result<_, _>>()?)
            }
        };
        object.insert(key.to_owned(), value);
    }
    if object.is_empty()
        && let Some(first) = fields.first()
        && first.selection.is_empty()
    {
        let why = format!(
            "say which fields of {}, `{} {{ … }}`",
            first.name, first.name
        );
        return Err(Wrong::at(first.at, why));
    }
    Ok(object.into())
}

impl<'s> About<'s> {
    fn name(self) -> &'static str {
        match self {
            Self::All => "__Schema",
            Self::Type(_) | Self::Named(_) => "__Type",
            Self::Field(_) => "__Field",
            Self::Argument(_) | Self::Condition => "__InputValue",
            Self::Word(_) => "__EnumValue",
            Self::Directive(_) => "__Directive",
        }
    }

    fn field(self, schema: &'s Schema, asked: &Named<'_>) -> Result<Stands<'s>, Wrong> {
        let text = |text: &str| {
            Stands::Value(if text.is_empty() {
                Value::Null
            } else {
                text.into()
            })
        };
        let none = || Stands::Value(Value::Null);
        Ok(match (self, asked.name) {
            (_, "__typename") => text(self.name()),
            (Self::All, "types") => {
                Stands::Each((0..schema.types.len()).map(Self::Named).collect())
            }
            (Self::All, "queryType") => Stands::One(Self::Named(schema.query)),
            (Self::All, "mutationType" | "subscriptionType" | "description") => none(),
            (Self::All, "directives") => {
                Stands::Each(["include", "skip"].map(Self::Directive).to_vec())
            }
            (Self::Type(Of::Named(of)), _) => return Self::Named(*of).field(schema, asked),
            (Self::Type(Of::List(_)), "kind") => text("LIST"),
            (Self::Type(Of::Always(_)), "kind") => text("NON_NULL"),
            (Self::Type(Of::List(of) | Of::Always(of)), "ofType") => Stands::One(Self::Type(of)),
            (Self::Named(of), name) => {
                let typed = schema.typed(of);
                match (name, &typed.is) {
                    ("kind", Is::Scalar) => text("SCALAR"),
                    ("kind", Is::Words(_)) => text("ENUM"),
                    ("kind", Is::Object(_)) => text("OBJECT"),
                    ("name", _) => text(&typed.name),
                    ("description", _) => text(&typed.about),
                    ("fields", Is::Object(fields)) => {
                        Stands::Each(fields.iter().map(Self::Field).collect())
                    }
                    ("interfaces", Is::Object(_)) => Stands::Each(Vec::new()),
                    ("enumValues", Is::Words(words)) => {
                        Stands::Each(words.iter().map(|word| Self::Word(word)).collect())
                    }
                    _ if TYPE.contains(&name) => none(),
                    _ => return Err(self.has_no(asked)),
                }
            }
            (Self::Type(_), name) if TYPE.contains(&name) => none(),
            (Self::Field(field), "name") => text(&field.name),
            (Self::Field(field), "description") => text(&field.about),
            (Self::Field(field), "args") => {
                Stands::Each(field.arguments.iter().map(Self::Argument).collect())
            }
            (Self::Field(field), "type") => Stands::One(Self::Type(&field.of)),
            (Self::Argument(argument), "name") => text(&argument.name),
            (Self::Argument(argument), "description") => text(&argument.about),
            (Self::Argument(argument), "type") => Stands::One(Self::Type(&argument.of)),
            (Self::Condition, "name") => text("if"),
            (Self::Condition, "type") => Stands::One(Self::Type(&schema.condition)),
            (Self::Condition, "description") => none(),
            (Self::Argument(_) | Self::Condition, "defaultValue") => none(),
            (Self::Word(word), "name") => text(word),
            (Self::Word(_), "description") => none(),
            (
                Self::Field(_) | Self::Argument(_) | Self::Condition | Self::Word(_),
                "isDeprecated",
            )
            | (Self::Directive(_), "isRepeatable") => Stands::Value(false.into()),
            (
                Self::Field(_) | Self::Argument(_) | Self::Condition | Self::Word(_),
                "deprecationReason",
            ) => none(),
            (Self::Directive(name), "name") => text(name),
            (Self::Directive(_), "description") => none(),
            (Self::Directive(_), "locations") => {
                Stands::Value(json!(["FIELD", "FRAGMENT_SPREAD", "INLINE_FRAGMENT"]))
            }
            (Self::Directive(_), "args") => Stands::Each(vec![Self::Condition]),
            _ => return Err(self.has_no(asked)),
        })
    }

    fn has_no(self, asked: &Named<'_>) -> Wrong {
        let why = format!("{} has no field {}", self.name(), asked.name);
        Wrong::at(asked.at, why)
    }
}

/// All that may be asked of a type, of whatever sort.
const TYPE: [&str; 11] = [
    "kind",
    "name",
    "description",
    "fields",
    "interfaces",
    "possibleTypes",
    "enumValues",
    "inputFields",
    "ofType",
    "specifiedByURL",
    "isOneOf",
];

/// All of it as text, each type with its fields.
pub fn written(schema: &Schema) -> String {
    let mut out = String::new();
    let about = |out: &mut String, before: &str, about: &str| {
        if !about.is_empty() {
            let _ = writeln!(out, "{before}{}", Value::from(about));
        }
    };
    for typed in &schema.types {
        match &typed.is {
            Is::Scalar if BUILT_IN.contains(&typed.name.as_str()) => continue,
            Is::Scalar => {
                about(&mut out, "", &typed.about);
                let _ = writeln!(out, "scalar {}\n", typed.name);
            }
            Is::Words(words) => {
                about(&mut out, "", &typed.about);
                let _ = writeln!(
                    out,
                    "enum {} {{\n  {}\n}}\n",
                    typed.name,
                    words.join("\n  ")
                );
            }
            Is::Object(fields) => {
                about(&mut out, "", &typed.about);
                let _ = writeln!(out, "type {} {{", typed.name);
                for field in fields {
                    about(&mut out, "  ", &field.about);
                    let _ = write!(out, "  {}", field.name);
                    if !field.arguments.is_empty() {
                        out.push_str("(\n");
                        for one in &field.arguments {
                            about(&mut out, "    ", &one.about);
                            let _ = writeln!(out, "    {}: {}", one.name, schema.written(&one.of));
                        }
                        out.push_str("  )");
                    }
                    let _ = writeln!(out, ": {}", schema.written(&field.of));
                }
                out.push_str("}\n\n");
            }
        }
    }
    out
}

/// Known to whoever knows the language.
const BUILT_IN: [&str; 5] = ["ID", "String", "Int", "Float", "Boolean"];
