//! How modules meet that do not know each other. One that is below others tells what happens in it, in the transaction in which it
//! does, and whoever is above hears it there: he adds his part, or refuses, and then none of it was. And it asks what only one
//! above it knows. Both are said by a type of the module that tells or asks. What nobody tells but somebody hears, and what is
//! asked and nobody answers, does not start. A module that knows another calls its functions: that needs none of this.

use std::{
    any::{Any, TypeId, type_name},
    collections::HashMap,
    sync::Arc,
};

use anyhow::anyhow;
use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{Account, Id, Reader, Result, Tx};

/// Something that happened, told while its transaction is open: `struct Received { order: Id<Order> }`.
pub trait Happening: Send + Sync + 'static {
    /// `purchasing.received`: whose it is, and what.
    const NAME: &'static str;

    /// The record it is about, where whoever hears it may do what has the same told of another: an order that is held back holds back the
    /// next one. Told of that one it goes on; told again of one it is still being told of it would go round for ever, and is refused as
    /// a mistake. None: it is not told again within itself, whatever it is about.
    fn about(&self) -> Option<Uuid> {
        None
    }
}

/// Something one module asks that another knows: `struct Ordered { product: Id<Product> }`, answered by a `bool`.
pub trait Question: Send + Sync + 'static {
    /// `products.ordered`: who asks, and what.
    const NAME: &'static str;
    type Answer: Send + 'static;
}

/// What people are called and where they belong, which only the system knows: for what tells another system of them.
/// It is answered whoever asks: who asks sees to it first that he may know, and passes on no account that a request named.
#[derive(Clone, Debug)]
pub struct WhoTheyAre {
    pub accounts: Vec<Id<Account>>,
}

/// One of them.
#[derive(Clone, Debug, Default)]
pub struct Known {
    pub name: Option<String>,
    /// What the system has him in, as it groups people: the one he is in, and then those that one is within, one after another.
    pub groups: Vec<OneGroup>,
}
#[derive(Clone, Debug)]
pub struct OneGroup {
    pub id: Uuid,
    pub name: String,
}

impl Question for WhoTheyAre {
    const NAME: &'static str = "accounts.who_they_are";
    /// Who is not known has none.
    type Answer = HashMap<Id<Account>, Known>;
}

/// Somebody leaves: whoever knows something of him takes it away, or refuses.
#[derive(Clone, Copy, Debug)]
pub struct Leaves {
    pub account: Id<Account>,
    pub how: Departure,
}

impl Happening for Leaves {
    const NAME: &'static str = "accounts.leaves";
    fn about(&self) -> Option<Uuid> {
        Some(self.account.uuid())
    }
}

/// Somebody who was shut out is let in again, with all he held.
#[derive(Clone, Copy, Debug)]
pub struct Returns {
    pub account: Id<Account>,
}

impl Happening for Returns {
    const NAME: &'static str = "accounts.returns";
    fn about(&self) -> Option<Uuid> {
        Some(self.account.uuid())
    }
}

/// Somebody has shown that he reads what is sent to this address: at sign-up, by a letter, or by a login elsewhere that is trusted
/// with it. Whoever knew him by the address only knows now which account is his.
#[derive(Clone, Debug)]
pub struct Verified {
    pub account: Id<Account>,
    pub address: String,
}

impl Happening for Verified {
    const NAME: &'static str = "accounts.verified";
}

/// How somebody leaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Departure {
    /// He is shut out, and may be let in again.
    Disabled,
    /// His account is closed for good: what the system knows of him goes too.
    Closed,
}

type It = Arc<dyn Any + Send + Sync>;
type Hears = Arc<dyn Fn(Tx, It) -> BoxFuture<'static, Result<()>> + Send + Sync>;
type Answers =
    Arc<dyn Fn(Reader, It) -> BoxFuture<'static, Result<Box<dyn Any + Send>>> + Send + Sync>;

fn as_it_is<T: Send + Sync + 'static>(it: It) -> Result<Arc<T>> {
    it.downcast()
        .map_err(|_| anyhow!("another type than {}", type_name::<T>()).into())
}

/// What a module tells, hears, asks and answers.
#[derive(Default)]
pub struct Meets(Vec<(TypeId, &'static str, Part)>);

enum Part {
    Tells,
    Hears(Hears),
    Asks,
    AsksMaybe,
    Answers(Answers),
}

impl Meets {
    pub fn tells<H: Happening>(&mut self) {
        self.0.push((TypeId::of::<H>(), H::NAME, Part::Tells));
    }
    pub fn hears<H: Happening, F, Fut>(&mut self, hears: F)
    where
        F: Fn(Tx, Arc<H>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        let hears: Hears = Arc::new(move |tx, it| match as_it_is(it) {
            Ok(it) => Box::pin(hears(tx, it)),
            Err(error) => Box::pin(async { Err(error) }),
        });
        self.0
            .push((TypeId::of::<H>(), H::NAME, Part::Hears(hears)));
    }
    pub fn asks<Q: Question>(&mut self) {
        self.0.push((TypeId::of::<Q>(), Q::NAME, Part::Asks));
    }
    pub fn asks_maybe<Q: Question>(&mut self) {
        self.0.push((TypeId::of::<Q>(), Q::NAME, Part::AsksMaybe));
    }
    pub fn answers<Q: Question, F, Fut>(&mut self, answers: F)
    where
        F: Fn(Reader, Arc<Q>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Q::Answer>> + Send + 'static,
    {
        let answers: Answers = Arc::new(move |db, it| match as_it_is(it) {
            Ok(it) => {
                let answer = answers(db, it);
                Box::pin(async move { Ok(Box::new(answer.await?) as Box<dyn Any + Send>) })
            }
            Err(error) => Box::pin(async { Err(error) }),
        });
        self.0
            .push((TypeId::of::<Q>(), Q::NAME, Part::Answers(answers)));
    }
}

/// Where modules meet in one system: who tells and hears what, in the order of the modules, and who asks and answers what.
#[derive(Default)]
pub struct Meetings {
    told: HashMap<TypeId, Told>,
    asked: HashMap<TypeId, Asked>,
}

#[derive(Default)]
struct Told {
    name: &'static str,
    tells: Vec<&'static str>,
    hears: Vec<(&'static str, Hears)>,
}

#[derive(Default)]
struct Asked {
    name: &'static str,
    asks: Vec<&'static str>,
    /// The first that does not go on without an answer.
    needs: Option<&'static str>,
    answers: Vec<(&'static str, Answers)>,
}

impl Meetings {
    pub fn add(&mut self, module: &'static str, meets: Meets) {
        for (id, name, part) in meets.0 {
            match part {
                Part::Tells => self.told_of(id, name).tells.push(module),
                Part::Hears(hears) => self.told_of(id, name).hears.push((module, hears)),
                Part::Asks => {
                    let asked = self.asked_of(id, name);
                    asked.asks.push(module);
                    asked.needs.get_or_insert(module);
                }
                Part::AsksMaybe => self.asked_of(id, name).asks.push(module),
                Part::Answers(answers) => self.asked_of(id, name).answers.push((module, answers)),
            }
        }
    }

    fn told_of(&mut self, id: TypeId, name: &'static str) -> &mut Told {
        let told = self.told.entry(id).or_default();
        told.name = name;
        told
    }

    fn asked_of(&mut self, id: TypeId, name: &'static str) -> &mut Asked {
        let asked = self.asked.entry(id).or_default();
        asked.name = name;
        asked
    }

    /// What does not meet, each in a line.
    pub fn wrong(&self) -> Vec<String> {
        let mut wrong = Vec::new();
        for told in self.told.values().filter(|told| told.tells.is_empty()) {
            let who = told.hears.first().map_or("", |(module, _)| *module);
            wrong.push(format!(
                "the module {who} hears {}, which no module tells: Module::tells",
                told.name
            ));
        }
        for asked in self.asked.values() {
            match asked.answers.as_slice() {
                [] => wrong.extend(asked.needs.map(|who| {
                    format!(
                        "the module {who} asks {}, and no module answers it: Module::answers, or Module::asks_maybe where it goes on without",
                        asked.name
                    )
                })),
                [_] => {}
                [(one, _), (other, _), ..] => wrong.push(format!(
                    "{} is answered twice: in the module {one} and in the module {other}",
                    asked.name
                )),
            }
        }
        wrong.sort();
        wrong
    }

    /// Who meets by what, for `parts`.
    pub fn described(&self) -> Value {
        let mut told: Vec<_> = self.told.values().collect();
        told.sort_by_key(|told| told.name);
        let mut asked: Vec<_> = self.asked.values().collect();
        asked.sort_by_key(|asked| asked.name);
        let told = told.iter().map(|t| {
            let by: Vec<_> = t.hears.iter().map(|(module, _)| *module).collect();
            json!({"name": t.name, "by": t.tells, "heard_by": by})
        });
        let asked = asked.iter().map(|a| {
            let by: Vec<_> = a.answers.iter().map(|(module, _)| *module).collect();
            json!({"name": a.name, "by": a.asks, "answered_by": by})
        });
        json!({"told": told.collect::<Vec<_>>(), "asked": asked.collect::<Vec<_>>()})
    }
}

tokio::task_local! {
    /// What is being told, one within the other, and of which record.
    static TELLING: Vec<(&'static str, Option<Uuid>)>;
}

/// Told so deep within each other, one record after the other, they are more than one transaction is to hold.
const DEEPEST: usize = 16;

/// The way there, for whoever has to find where it goes round: `orders.held 0195… → orders.held 0196…`.
fn way(telling: &[(&'static str, Option<Uuid>)]) -> String {
    let each = telling.iter().map(|(name, about)| match about {
        Some(id) => format!("{name} {id}"),
        None => (*name).to_owned(),
    });
    each.collect::<Vec<_>>().join(" → ")
}

/// Whether this is what a module does when it hears what another tells.
pub(crate) fn is_telling() -> bool {
    TELLING
        .try_with(|telling| !telling.is_empty())
        .unwrap_or(false)
}

impl Tx {
    /// Tells what happened, here and now, in this transaction: each module that hears it ([`Meets`]) does its part before this
    /// goes on, one after the other in the order of the modules, as whoever is calling. Where one refuses, all of this is refused.
    pub async fn tell<H: Happening>(&self, it: H) -> Result<()> {
        let meetings: Arc<Meetings> = self.shared()?;
        let told = meetings.told.get(&TypeId::of::<H>());
        let told = told
            .filter(|told| !told.tells.is_empty())
            .ok_or_else(|| anyhow!("{} is told, and no module says so: Module::tells", H::NAME))?;
        let mut telling = TELLING.try_with(Clone::clone).unwrap_or_default();
        let about = it.about();
        // Told again while it is still being told, it would go round for ever; of another record it goes on.
        let mut same = telling.iter().filter(|(name, _)| *name == H::NAME);
        let again = same.any(|(_, one)| *one == about || one.is_none() || about.is_none());
        let deep = telling.len() >= DEEPEST;
        telling.push((H::NAME, about));
        if again {
            let how = match about {
                Some(_) => "whoever hears it does not tell it of the same record again",
                None => {
                    "where it is of another record each time, Happening::about says of which; else whoever hears it does not tell it again"
                }
            };
            return Err(anyhow!(
                "{} is told within itself: {}. {how}",
                H::NAME,
                way(&telling)
            )
            .into());
        }
        if deep {
            return Err(anyhow!("{} is told more than {DEEPEST} deep: {}. What goes from one record to the next without an end is a task for each (tx.enqueue)", H::NAME, way(&telling)).into());
        }
        let it: It = Arc::new(it);
        TELLING
            .scope(telling, async {
                for (_, hears) in &told.hears {
                    hears(self.clone(), it.clone()).await?;
                }
                Ok(())
            })
            .await
    }
}

impl Reader {
    /// Asks what another module knows ([`Meets`]), here and now: it looks in the same transaction, as whoever is calling.
    pub async fn ask<Q: Question>(&self, question: Q) -> Result<Q::Answer> {
        let answer = self.ask_maybe(question).await?;
        answer.ok_or_else(|| {
            anyhow!(
                "nobody answers {}: where it goes on without, db.ask_maybe(…)",
                Q::NAME
            )
            .into()
        })
    }
    /// The same; none where no module of this system answers it, which its module says that it asks by `Module::asks_maybe`: for what is
    /// better known, and does without where the module that knows it is not among them.
    pub async fn ask_maybe<Q: Question>(&self, question: Q) -> Result<Option<Q::Answer>> {
        let meetings: Arc<Meetings> = self.shared()?;
        let asked = meetings.asked.get(&TypeId::of::<Q>());
        let asked = asked
            .filter(|asked| !asked.asks.is_empty())
            .ok_or_else(|| anyhow!("{} is asked, and no module says so: Module::asks", Q::NAME))?;
        let Some((_, answers)) = asked.answers.first() else {
            return Ok(None);
        };
        let answer = answers(self.clone(), Arc::new(question)).await?;
        let answer = answer
            .downcast::<Q::Answer>()
            .map_err(|_| anyhow!("{} is answered by something else", Q::NAME))?;
        Ok(Some(*answer))
    }
}
