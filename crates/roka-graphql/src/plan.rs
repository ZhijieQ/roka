//! What a question comes to: which addresses are asked, with what, and what is taken of each answer. It is all known, and what it costs
//! is reckoned, before anything is asked.

use std::{collections::HashMap, sync::Arc};

use roka_core::{LIST_LARGEST, LIST_USUAL};
use roka_web::{Asked, Endpoint, Rows, Server};
use serde_json::{Map, Value};

use crate::{
    Limits,
    question::{At, Directive, Field as Named, Operation, Questions, Said, Selected},
    schema::{Argument, Field, From, Is, Of, Schema, Type},
    told,
    wrong::Wrong,
};

/// No list gives more at once.
pub const AT_ONCE: usize = LIST_LARGEST as usize;
/// What a list gives where nothing is said, and how many of each of many.
const USUAL: usize = LIST_USUAL as usize;
const USUAL_OF_EACH: usize = 5;

/// What is taken of each object that stands somewhere, in the order of the answer.
#[derive(Debug, Default)]
pub struct Chosen {
    pub picks: Vec<Pick>,
    /// Another address is asked for some of it.
    pub goes_on: bool,
}

#[derive(Debug)]
pub struct Pick {
    /// `"key":` as it is written before it; none of what is only read to go on by.
    pub key: Option<String>,
    pub name: String,
    pub takes: Takes,
}

pub enum Takes {
    /// The same in every one.
    Known(String),
    /// The field called so, whole or what is chosen of it.
    Field(Option<Chosen>),
    /// The id that the field called so holds, or that of the record it names.
    Id,
    /// The record that the field called so names. The last picked of it is its id.
    One { list: Arc<Endpoint>, inner: Chosen },
    /// Those that name it by `by`, so many at most; asked with this. Of each group the last picked is whom they name.
    Many {
        list: Arc<Endpoint>,
        by: String,
        each: usize,
        asked: Box<Asked>,
        inner: Chosen,
    },
    /// What belongs to it: the rows, and whose they are.
    Rows {
        rows: Arc<Rows>,
        list: Arc<Endpoint>,
        inner: Chosen,
    },
}

impl Chosen {
    fn of(picks: Vec<Pick>) -> Self {
        let goes_on = picks.iter().any(|pick| match &pick.takes {
            Takes::Field(Some(inner)) => inner.goes_on,
            Takes::Field(None) | Takes::Known(_) | Takes::Id => false,
            Takes::One { .. } | Takes::Many { .. } | Takes::Rows { .. } => true,
        });
        Self { picks, goes_on }
    }
    /// Told by the id in this field, which is read and not given.
    fn by(mut self, name: &str) -> Self {
        self.picks.push(Pick {
            key: None,
            name: name.to_owned(),
            takes: Takes::Id,
        });
        self
    }
}

impl std::fmt::Debug for Takes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Known(_) => "Known",
            Self::Field(_) => "Field",
            Self::Id => "Id",
            Self::One { .. } => "One",
            Self::Many { .. } => "Many",
            Self::Rows { .. } => "Rows",
        })
    }
}

/// One field of the question itself.
pub struct Root {
    pub key: String,
    pub does: Does,
}

pub enum Does {
    Known(Value),
    /// What there is to ask for: only for whom that is told.
    Tells(Value),
    Asks {
        at: Arc<Endpoint>,
        asked: Asked,
        inner: Option<Chosen>,
    },
}

pub struct Plan {
    pub roots: Vec<Root>,
    /// How many addresses are asked for it, where no answer brings more records than a list gives at once.
    pub asks: usize,
}

impl Plan {
    /// Something of it is what there is to ask for.
    pub fn asks_what_there_is(&self) -> bool {
        let mut all = self.roots.iter();
        all.any(|root| matches!(root.does, Does::Tells(_)))
    }
}

type Planned<T> = Result<T, Wrong>;

pub fn plan(
    schema: &Schema,
    limits: &Limits,
    questions: &Questions<'_>,
    operation: Option<&str>,
    variables: &Map<String, Value>,
) -> Planned<Plan> {
    let operation = one_of(questions, operation)?;
    planned(schema, limits, questions, operation, Some(variables))
}

/// Whether each of its operations can be asked, whatever is given for the variables.
pub fn fits(schema: &Schema, limits: &Limits, questions: &Questions<'_>) -> Planned<()> {
    for operation in &questions.operations {
        planned(schema, limits, questions, operation, None)?;
    }
    Ok(())
}

/// These addresses at once, each whole and by what stands here.
pub fn whole(server: &Server, limits: &Limits, addresses: &[&str]) -> Planned<Plan> {
    let mut roots = Vec::with_capacity(addresses.len());
    for address in addresses {
        let (path, given) = address.split_once('?').unwrap_or((address, ""));
        let mut all = server.endpoints().iter();
        let found = all.find(|at| at.path() == path && at.may_stand_beside());
        let Some(at) = found.filter(|_| !path.contains('{')) else {
            let why = format!("{path} is no address without an id in it that can be a part of it");
            return Err(Wrong::new(why));
        };
        let mut asked = Asked::default();
        for one in given.split('&').filter(|one| !one.is_empty()) {
            let (name, is) = one.split_once('=').unwrap_or((one, ""));
            let mut takes = at.parameters().iter();
            if !takes.any(|one| one["name"] == name) || is.contains(['%', '+']) {
                let why = format!("{path} takes no {one}: each is its name and its value as text");
                return Err(Wrong::new(why));
            }
            asked.query.insert(name.to_owned(), is.into());
        }
        roots.push(Root {
            key: (*address).to_owned(),
            does: Does::Asks {
                at: at.clone(),
                asked,
                inner: None,
            },
        });
    }
    let asks = roots.len();
    if asks > limits.asks {
        return Err(Wrong::too_large("asks", asks, limits.asks));
    }
    Ok(Plan { roots, asks })
}

fn planned<'a>(
    schema: &Schema,
    limits: &Limits,
    questions: &Questions<'a>,
    operation: &Operation<'a>,
    given: Option<&Map<String, Value>>,
) -> Planned<Plan> {
    if operation.does != "query" {
        let why = format!(
            "a {} is not asked here: what changes something has an address of its own, and what is sent live is asked for by GET",
            operation.does
        );
        return Err(Wrong::at(operation.at, why));
    }
    let mut planning = Planning {
        schema,
        limits,
        questions,
        variables: HashMap::new(),
        fields: 0,
        most: limits.fields,
        asks: 0,
        rows: 0,
    };
    planning.variables(operation, given)?;
    let mut roots = Vec::new();
    for (key, fields) in planning.collected("Query", [&operation.selection])? {
        let Some(first) = fields.first() else {
            continue;
        };
        let does = match first.name {
            "__typename" => Does::Known("Query".into()),
            "__schema" | "__type" => {
                let before = (planning.fields, planning.most);
                (planning.fields, planning.most) = (0, told::MOST);
                let told = told::tell(&mut planning, &fields)?;
                (planning.fields, planning.most) = before;
                Does::Tells(told)
            }
            _ => planning.root(&fields)?,
        };
        roots.push(Root {
            key: key.to_owned(),
            does,
        });
    }
    for (what, is, most) in [
        ("asks", planning.asks, limits.asks),
        ("rows", planning.rows, limits.rows),
    ] {
        if is > most {
            return Err(Wrong::too_large(what, is, most));
        }
    }
    Ok(Plan {
        roots,
        asks: planning.asks,
    })
}

fn one_of<'d, 'a>(questions: &'d Questions<'a>, name: Option<&str>) -> Planned<&'d Operation<'a>> {
    let mut all = questions.operations.iter();
    match name {
        Some(name) => all
            .find(|one| one.name == Some(name))
            .ok_or_else(|| Wrong::new(format!("there is no operation called {name}"))),
        None => match questions.operations.as_slice() {
            [one] => Ok(one),
            [] => Err(Wrong::new("nothing is asked")),
            _ => Err(Wrong::new(
                "there are several operations: operationName says which is meant",
            )),
        },
    }
}

pub struct Planning<'p, 'a> {
    pub schema: &'p Schema,
    limits: &'p Limits,
    questions: &'p Questions<'a>,
    variables: HashMap<&'p str, Variable>,
    /// How many fields it has, and how many it may have.
    fields: usize,
    most: usize,
    asks: usize,
    rows: usize,
}

struct Variable {
    of: Of,
    /// What it holds; none where nothing was said of it.
    is: Option<Value>,
    /// It has to be said, and here it is not known what will be.
    open: bool,
}

/// Where a selection stands: how deep, how many objects it is of, and how many records stand in the `data` of each.
#[derive(Clone, Copy)]
struct Place {
    deep: usize,
    many: usize,
    data: Option<usize>,
}

impl<'p, 'a> Planning<'p, 'a> {
    /// `given`: none where it is not asked now, only looked at.
    fn variables(
        &mut self,
        operation: &'p Operation<'a>,
        given: Option<&Map<String, Value>>,
    ) -> Planned<()> {
        for one in &operation.variables {
            let of = self.meant(&one.of, one.at)?;
            let what = format!("${}", one.name);
            let said = match given.and_then(|all| all.get(one.name)) {
                Some(value) => Some(Said::from(value)),
                None => one.usual.clone(),
            };
            let is = said.map(|said| self.fits(&of, said, &what, one.at));
            let is = is.transpose()?;
            let open = is.is_none() && matches!(of, Of::Always(_));
            if open && given.is_some() {
                let why = format!("{what} is wanted, and nothing was given for it");
                return Err(Wrong::at(one.at, why));
            }
            self.variables.insert(one.name, Variable { of, is, open });
        }
        Ok(())
    }

    fn meant(&self, of: &crate::question::Of<'_>, at: At) -> Planned<Of> {
        use crate::question::Of as Written;
        Ok(match of {
            Written::Named(name) => {
                let there = self
                    .schema
                    .called(name)
                    .filter(|of| !matches!(self.schema.typed(*of).is, Is::Object(_)));
                Of::Named(there.ok_or_else(|| {
                    Wrong::at(
                        at,
                        format!("there is no {name} that something can be asked with"),
                    )
                })?)
            }
            Written::List(of) => Of::List(Box::new(self.meant(of, at)?)),
            Written::Always(of) => Of::Always(Box::new(self.meant(of, at)?)),
        })
    }

    /// The value as JSON, where it is one of this type.
    fn fits(&self, of: &Of, said: Said<'_>, what: &str, at: At) -> Planned<Value> {
        let no = |there: &str| {
            Err(Wrong::at(
                at,
                format!(
                    "{what} takes {}, and was given {there}",
                    self.schema.written(of)
                ),
            ))
        };
        if let Said::Variable(name) = said {
            let known = self.variables.get(name);
            let known = known.ok_or_else(|| {
                Wrong::at(at, format!("${name} is no variable of this operation"))
            })?;
            if known.of.named() != of.named() {
                return no(&format!(
                    "${name}, which is {}",
                    self.schema.written(&known.of)
                ));
            }
            return match &known.is {
                None if known.open => Ok(Value::Null),
                Some(value) => self.fits(of, Said::from(value), what, at),
                None => self.fits(of, Said::Null, what, at),
            };
        }
        let named = match (of, said) {
            (Of::Always(_), Said::Null) => return no("null"),
            (Of::Always(of), said) => return self.fits(of, said, what, at),
            (_, Said::Null) => return Ok(Value::Null),
            (Of::List(of), Said::List(all)) => {
                let all = all.into_iter().map(|one| self.fits(of, one, what, at));
                return Ok(Value::Array(all.collect::<Planned<_>>()?));
            }
            (Of::List(of), one) => return Ok(Value::Array(vec![self.fits(of, one, what, at)?])),
            (Of::Named(of), said) => (self.schema.typed(*of), said),
        };
        Ok(match named {
            (typed, Said::Word(word)) => match &typed.is {
                Is::Words(words) if words.iter().any(|one| one == word) => word.into(),
                Is::Words(words) => {
                    return no(&format!("{word}: it is one of {}", words.join(", ")));
                }
                Is::Scalar | Is::Object(_) => return no(word),
            },
            (typed, Said::Text(text)) => match (&typed.is, typed.name.as_str()) {
                (Is::Words(words), _) if words.contains(&text) => text.into(),
                (Is::Words(words), _) => {
                    return no(&format!("{text:?}: it is one of {}", words.join(", ")));
                }
                (_, "Int" | "Long" | "Float" | "Boolean") => return no("a text"),
                _ => text.into(),
            },
            (typed, Said::Number(number)) => match (typed.name.as_str(), number.as_i64()) {
                ("Int", Some(whole)) if i32::try_from(whole).is_ok() => whole.into(),
                ("Long", Some(whole)) => whole.into(),
                ("ID", Some(whole)) => whole.to_string().into(),
                ("Float", _) => Value::Number(number),
                _ => return no(&number.to_string()),
            },
            (typed, Said::Bool(is)) if typed.name == "Boolean" => is.into(),
            (_, Said::Bool(_)) => return no("true or false"),
            (_, Said::List(_)) => return no("a list"),
            (_, Said::Object(_) | Said::Variable(_) | Said::Null) => return no("an object"),
        })
    }

    /// What a variable holds, where something was said of it.
    pub fn given(&self, name: &str) -> Option<&Value> {
        self.variables.get(name)?.is.as_ref()
    }

    /// Whether what stands behind these directives is asked for.
    fn is_asked(&self, when: &[Directive<'_>]) -> Planned<bool> {
        for one in when {
            let skips = match one.name {
                "skip" => true,
                "include" => false,
                other => {
                    return Err(Wrong::at(
                        one.at,
                        format!("there is no @{other} here, only @include and @skip"),
                    ));
                }
            };
            let [("if", said)] = one.arguments.as_slice() else {
                return Err(Wrong::at(
                    one.at,
                    format!("@{} takes if: true or false", one.name),
                ));
            };
            if self.fits(
                &self.schema.condition,
                said.clone(),
                &format!("@{}(if:)", one.name),
                one.at,
            )? == Value::Bool(skips)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The fields of these selections, those that have the same key together, in the order they are first asked for.
    pub fn collected<'s>(
        &mut self,
        of: &str,
        selections: impl IntoIterator<Item = &'s Vec<Selected<'a>>>,
    ) -> Planned<Vec<(&'a str, Vec<&'s Named<'a>>)>>
    where
        'p: 's,
    {
        let mut all = Vec::new();
        for selection in selections {
            self.collects(of, selection, &mut Vec::new(), &mut all)?;
        }
        for (key, fields) in &all {
            let mut fields = fields.iter();
            let Some(first) = fields.next() else { continue };
            if let Some(other) =
                fields.find(|one| one.name != first.name || one.arguments != first.arguments)
            {
                let why = format!(
                    "{key} is asked for twice, and not for the same: give one of them another name, `other: {}`",
                    other.name
                );
                return Err(Wrong::at(other.at, why));
            }
        }
        Ok(all)
    }

    fn collects<'s>(
        &mut self,
        of: &str,
        selection: &'s [Selected<'a>],
        within: &mut Vec<&'a str>,
        all: &mut Vec<(&'a str, Vec<&'s Named<'a>>)>,
    ) -> Planned<()>
    where
        'p: 's,
    {
        for one in selection {
            self.fields += 1;
            if self.fields > self.most {
                return Err(Wrong::too_large("fields", self.fields, self.most));
            }
            match one {
                Selected::Field(field) => {
                    if !self.is_asked(&field.when)? {
                        continue;
                    }
                    match all.iter_mut().find(|(key, _)| *key == field.key) {
                        Some((_, same)) => same.push(field),
                        None => all.push((field.key, vec![field])),
                    }
                }
                Selected::Inline {
                    at,
                    on,
                    when,
                    selection,
                } => {
                    if let Some(on) = on.filter(|on| *on != of) {
                        return Err(Wrong::at(*at, format!("this is {of}, never {on}")));
                    }
                    if self.is_asked(when)? {
                        self.collects(of, selection, within, all)?;
                    }
                }
                Selected::Spread { at, name, when } => {
                    let questions: &'p Questions<'a> = self.questions;
                    let fragment = questions.fragments.get(name);
                    let fragment = fragment
                        .ok_or_else(|| Wrong::at(*at, format!("there is no fragment {name}")))?;
                    if fragment.on != of {
                        return Err(Wrong::at(
                            *at,
                            format!("{name} is of {}, and this is {of}", fragment.on),
                        ));
                    }
                    if within.contains(name) {
                        return Err(Wrong::at(
                            fragment.at,
                            format!("the fragment {name} is within itself"),
                        ));
                    }
                    if self.is_asked(when)? {
                        within.push(name);
                        self.collects(of, &fragment.selection, within, all)?;
                        within.pop();
                    }
                }
            }
        }
        Ok(())
    }

    fn field(&self, of: Type, asked: &Named<'_>) -> Planned<&'p Field> {
        let schema: &'p Schema = self.schema;
        let found = schema
            .fields(of)
            .iter()
            .find(|field| field.name == asked.name);
        found.ok_or_else(|| {
            let why = format!("{} has no field {}", schema.typed(of).name, asked.name);
            Wrong::at(asked.at, why)
        })
    }

    /// What it is asked with, each where it stands.
    fn asked(&self, of: &[Argument], field: &Named<'a>) -> Planned<Asked> {
        if let Some((name, _)) = field
            .arguments
            .iter()
            .find(|(name, _)| of.iter().all(|one| one.name != *name))
        {
            return Err(Wrong::at(
                field.at,
                format!("{} is not asked with {name}", field.name),
            ));
        }
        let mut asked = Asked::default();
        for one in of {
            let said = field.arguments.iter().find(|(name, _)| *name == one.name);
            let said = said.map_or(Said::Null, |(_, said)| said.clone());
            let what = format!("{} of {}", one.name, field.name);
            let value = self.fits(&one.of, said, &what, field.at)?;
            if !value.is_null() {
                let place = if one.in_path {
                    &mut asked.path
                } else {
                    &mut asked.query
                };
                place.insert(one.name.clone(), value);
            }
        }
        Ok(asked)
    }

    fn root(&mut self, fields: &[&'_ Named<'a>]) -> Planned<Does> {
        let Some(first) = fields.first() else {
            return Ok(Does::Known(Value::Null));
        };
        let field = self.field(self.schema.query, first)?;
        let asked = self.asked(&field.arguments, first)?;
        let From::Address(at) = &field.from else {
            return Ok(Does::Known(Value::Null));
        };
        self.asks += 1;
        let data = at.lists().map(|_| {
            let said = ["limit", "page_size"]
                .iter()
                .find_map(|name| asked.query.get(*name)?.as_u64());
            how_many(said, USUAL)
        });
        self.rows += data.unwrap_or(1);
        let place = Place {
            deep: 1,
            many: 1,
            data,
        };
        let inner = self.inner(&field.of, fields, place)?;
        Ok(Does::Asks {
            at: at.clone(),
            asked,
            inner,
        })
    }

    /// What is chosen of what this field gives; none of what is given as it stands.
    fn inner(&mut self, of: &Of, fields: &[&Named<'a>], place: Place) -> Planned<Option<Chosen>> {
        let (of, Some(first)) = (of.named(), fields.first()) else {
            return Ok(None);
        };
        let typed = self.schema.typed(of);
        match (&typed.is, first.selection.is_empty()) {
            (Is::Object(_), true) => {
                let why = format!(
                    "{} is a {}: say which of its fields, `{} {{ … }}`",
                    first.name, typed.name, first.name
                );
                Err(Wrong::at(first.at, why))
            }
            (Is::Object(_), false) => self.chosen(of, fields, place).map(Some),
            (Is::Scalar | Is::Words(_), true) => Ok(None),
            (Is::Scalar | Is::Words(_), false) => {
                Err(Wrong::at(first.at, format!("{} has no fields", first.name)))
            }
        }
    }

    fn chosen(&mut self, of: Type, fields: &[&Named<'a>], place: Place) -> Planned<Chosen> {
        let deep = place.deep + 1;
        if deep > self.limits.depth {
            return Err(Wrong::too_large("depth", deep, self.limits.depth));
        }
        let mut picks = Vec::new();
        for (key, fields) in self.collected(
            &self.schema.typed(of).name,
            fields.iter().map(|one| &one.selection),
        )? {
            let Some(first) = fields.first() else {
                continue;
            };
            let key = Some(format!("\"{key}\":"));
            if first.name == "__typename" {
                let known = format!("\"{}\"", self.schema.typed(of).name);
                picks.push(Pick {
                    key,
                    name: String::new(),
                    takes: Takes::Known(known),
                });
                continue;
            }
            let field = self.field(of, first)?;
            let mut asked = self.asked(&field.arguments, first)?;
            let (place, data) = (
                Place {
                    deep,
                    data: None,
                    ..place
                },
                place.data,
            );
            let (name, takes) = match &field.from {
                From::Answer | From::Address(_) => {
                    let many = match data {
                        Some(data) if field.name == "data" => place.many * data,
                        _ => place.many,
                    };
                    (
                        field.name.clone(),
                        Takes::Field(self.inner(&field.of, &fields, Place { many, ..place })?),
                    )
                }
                From::One { by, list } => {
                    self.comes(place.many, AT_ONCE);
                    let inner = self.chosen(field.of.named(), &fields, place)?.by("id");
                    (
                        by.clone(),
                        Takes::One {
                            list: list.clone(),
                            inner,
                        },
                    )
                }
                From::Many { by, list } => {
                    let each = how_many(
                        asked.query.remove("limit").and_then(|said| said.as_u64()),
                        USUAL_OF_EACH,
                    );
                    self.comes(place.many * each, AT_ONCE / each * each);
                    let inner = self
                        .chosen(
                            field.of.named(),
                            &fields,
                            Place {
                                data: Some(each),
                                ..place
                            },
                        )?
                        .by("value");
                    (
                        "id".to_owned(),
                        Takes::Many {
                            list: list.clone(),
                            by: by.clone(),
                            each,
                            asked: Box::new(asked),
                            inner,
                        },
                    )
                }
                From::Rows { rows, list } => {
                    self.comes(place.many, AT_ONCE);
                    let of_it =
                        Takes::Field(Some(self.chosen(field.of.named(), &fields, place)?));
                    let each = Pick {
                        key: None,
                        name: "rows".to_owned(),
                        takes: of_it,
                    };
                    let inner = Chosen::of(vec![each]).by("of");
                    (
                        "id".to_owned(),
                        Takes::Rows {
                            rows: rows.clone(),
                            list: list.clone(),
                            inner,
                        },
                    )
                }
            };
            picks.push(Pick { key, name, takes });
        }
        Ok(Chosen::of(picks))
    }

    /// So many records more, of which one address gives so many at once.
    fn comes(&mut self, records: usize, at_once: usize) {
        self.rows += records;
        self.asks += records.div_ceil(at_once).max(1);
    }
}

/// How many of a list are asked for.
fn how_many(said: Option<u64>, usual: usize) -> usize {
    let said = said.map_or(usual, |said| usize::try_from(said).unwrap_or(AT_ONCE));
    said.clamp(1, AT_ONCE)
}
