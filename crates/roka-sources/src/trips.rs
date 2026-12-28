use std::{
    future::Future,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use anyhow::anyhow;
use futures_util::{FutureExt as _, future::BoxFuture};
use roka_calls::{No, Side, Twice};
use roka_core::{
    Caller, Context, Error, Reader, Refusal, Result,
    outside::{self, Answers},
};
use roka_tasks::Job;
use roka_web::Visit;
use tokio::time::timeout;

use crate::{
    Changes, MayWrite, Source, Sources, There,
    error::{Ended, Failure},
    made::Said,
    source::About,
    sources::Known,
};

const AGAIN_IN: Duration = Duration::from_secs(5);
const TRIES: usize = 3;

type Asks<'a> = BoxFuture<'a, std::result::Result<(), No<anyhow::Error>>>;

pub trait Goes: Sync {
    #[doc(hidden)]
    fn context(&self) -> &Context;
    #[doc(hidden)]
    fn reader(&self) -> BoxFuture<'_, Result<Reader>>;
    #[doc(hidden)]
    fn who(&self) -> Caller;
    #[doc(hidden)]
    fn action(&self) -> &str;
    #[doc(hidden)]
    fn version(&self) -> Option<i64>;
    #[doc(hidden)]
    fn is_visit(&self) -> bool;
    #[doc(hidden)]
    fn left(&self) -> Option<Duration>;
    #[doc(hidden)]
    fn goes<'a>(
        &'a self,
        side: &'a Side,
        twice: Twice<'a>,
        asks: Asks<'a>,
    ) -> BoxFuture<'a, Result<()>>;
}

impl Goes for Job {
    fn context(&self) -> &Context {
        roka_core::AtWork::context(self)
    }
    fn reader(&self) -> BoxFuture<'_, Result<Reader>> {
        self.read().boxed()
    }
    fn who(&self) -> Caller {
        self.caller()
    }
    fn action(&self) -> &str {
        self.name()
    }
    fn version(&self) -> Option<i64> {
        None
    }
    fn is_visit(&self) -> bool {
        false
    }
    fn left(&self) -> Option<Duration> {
        None
    }
    fn goes<'a>(
        &'a self,
        side: &'a Side,
        twice: Twice<'a>,
        asks: Asks<'a>,
    ) -> BoxFuture<'a, Result<()>> {
        self.call(side, twice, move || asks).boxed()
    }
}

impl Goes for Visit {
    fn context(&self) -> &Context {
        Self::context(self)
    }
    fn reader(&self) -> BoxFuture<'_, Result<Reader>> {
        Self::reader(self).boxed()
    }
    fn who(&self) -> Caller {
        self.caller().clone()
    }
    fn action(&self) -> &str {
        Self::action(self)
    }
    fn version(&self) -> Option<i64> {
        self.if_match()
    }
    fn is_visit(&self) -> bool {
        true
    }
    fn left(&self) -> Option<Duration> {
        Some(Self::left(self))
    }
    fn goes<'a>(
        &'a self,
        side: &'a Side,
        _: Twice<'a>,
        asks: Asks<'a>,
    ) -> BoxFuture<'a, Result<()>> {
        let went = async move {
            let went = self.aside(side.call(None, move || asks)).await;
            went.map_err(|failed| anyhow!("{failed:#}").into())
        };
        went.boxed()
    }
}

pub async fn look<O, W, F, Fut>(from: &impl Goes, source: Source<W>, work: F) -> Result<O>
where
    O: Send,
    F: Fn(There) -> Fut + Send + Sync,
    Fut: Future<Output = Result<O>> + Send,
{
    let trip = Trip::to(from, source.about, Twice::Harmless, false).await?;
    trip.goes(from, |there, _| {
        let done = work(there);
        async move { Ok(done.await?) }
    })
    .await
}

pub async fn change<O, F, Fut>(
    from: &impl Goes,
    source: Source<MayWrite>,
    twice: Twice<'_>,
    work: F,
) -> Result<O>
where
    O: Send,
    F: Fn(Changes) -> Fut + Send + Sync,
    Fut: Future<Output = Result<O>> + Send,
{
    let trip = Trip::to(from, source.about, twice, true).await?;
    trip.goes(from, |there, ending| {
        let changes = Changes::new(there);
        let done = work(changes.clone());
        async move {
            let out = done.await?;
            ending.store(true, Ordering::Release);
            let through = changes.commits().await;
            ending.store(false, Ordering::Release);
            through?;
            Ok(out)
        }
    })
    .await
}

type Ending = Arc<AtomicBool>;

struct Trip<'a> {
    sources: Arc<Sources>,
    about: About,
    twice: Twice<'a>,
    writes: bool,
    simulated: Option<Answers>,
    within: Duration,
}

impl<'a> Trip<'a> {
    async fn to(from: &impl Goes, about: About, twice: Twice<'a>, writes: bool) -> Result<Self> {
        let cx = from.context();
        let sources = cx.shared::<Sources>()?;
        let simulated = sources.known(about.name)?.way(cx).await?;
        let within = from
            .left()
            .map_or(about.within, |left| left.min(about.within));
        Ok(Self {
            sources,
            about,
            twice,
            writes,
            simulated,
            within,
        })
    }

    async fn goes<O, F, Fut>(&self, from: &impl Goes, once: F) -> Result<O>
    where
        O: Send,
        F: Fn(There, Ending) -> Fut + Send + Sync,
        Fut: Future<Output = std::result::Result<O, Ended>> + Send,
    {
        let known = self.sources.known(self.about.name)?;
        let side = known.side(self.simulated.is_some());
        let ended = Mutex::new(None);
        let said = Said::default();
        let asks = async {
            let ending = Ending::default();
            let tries = self.tries(known, &said, &ending, &once);
            let done = match timeout(self.within, tries).await {
                Ok(done) => done,
                Err(_) if ending.load(Ordering::Acquire) => {
                    let said = "it was told to keep it, and did not answer";
                    Err(Failure::Unknown(said.to_owned()).into())
                }
                Err(_) => Err(Failure::Away("it did not answer in time".to_owned()).into()),
            };
            let told = self.told(&done);
            *ended.lock().unwrap_or_else(PoisonError::into_inner) = Some(done);
            told
        };
        let went = from.goes(side, self.twice, asks.boxed()).await;
        if let Some(answers) = self.simulated {
            let said = said.lock().unwrap_or_else(PoisonError::into_inner).clone();
            let (cx, name) = (from.context(), self.about.name);
            let sent = outside::sent(cx, name, name, &said.into(), answers).await;
            if let Err(error) = sent {
                tracing::error!(%error, source = name, "what a simulated source was asked is not kept");
            }
        }
        let ended = ended.into_inner().unwrap_or_else(PoisonError::into_inner);
        self.outcome(from, went, ended)
    }

    async fn tries<O, F, Fut>(
        &self,
        known: &Known,
        said: &Said,
        ending: &Ending,
        once: &F,
    ) -> std::result::Result<O, Ended>
    where
        F: Fn(There, Ending) -> Fut,
        Fut: Future<Output = std::result::Result<O, Ended>>,
    {
        let mut tried = 0;
        loop {
            tried += 1;
            let simulated = match self.simulated {
                Some(Answers::Refuses) => {
                    return Err(Failure::Away("simulated: it refuses".to_owned()).into());
                }
                Some(answers) => {
                    answers.delays(self.within).await;
                    Some(said)
                }
                None => None,
            };
            let done = match known.begin(simulated, self.writes).await {
                Ok(there) => once(there, ending.clone()).await,
                Err(failure) => Err(failure.into()),
            };
            match done {
                Err(Ended::There(Failure::Again(why))) if tried < TRIES => {
                    tracing::debug!(source = self.about.name, why, "from the beginning");
                }
                done => return done,
            }
        }
    }

    fn told<O>(
        &self,
        done: &std::result::Result<O, Ended>,
    ) -> std::result::Result<(), No<anyhow::Error>> {
        let failure = match done {
            Ok(_) => return Ok(()),
            Err(Ended::There(failure)) => failure,
            Err(Ended::Here(_)) if self.twice == Twice::Double => {
                return Err(No::Refused(anyhow!("not done")));
            }
            Err(Ended::Here(_)) => return Ok(()),
        };
        let error = anyhow::Error::from(failure.clone());
        match failure {
            Failure::Away(_) | Failure::Again(_) => Err(No::NotDone(error)),
            Failure::Unknown(_) => Err(No::Unknown(error)),
            Failure::Unfit(_) | Failure::Refused(_) | Failure::Wrong(_) => {
                match self.twice == Twice::Double {
                    true => Err(No::Refused(error)),
                    false => Ok(()),
                }
            }
        }
    }

    fn outcome<O>(
        &self,
        from: &impl Goes,
        went: Result<()>,
        ended: Option<std::result::Result<O, Ended>>,
    ) -> Result<O> {
        let name = self.about.name;
        let refused = |status, code: &str, said: &str| {
            let no = Refusal::new(status, code).as_said(said);
            no.with("name", name)
        };
        let away = |went: Result<()>, said: &str| {
            tracing::warn!(source = name, said, "a source is away");
            match went {
                Err(error) if !from.is_visit() => error,
                _ => Refusal::new(503, "source_away")
                    .as_said(said)
                    .again_in(AGAIN_IN)
                    .with("name", name),
            }
        };
        let failure = match ended {
            Some(Ok(done)) => return Ok(done),
            Some(Err(Ended::Here(error))) => return Err(error),
            Some(Err(Ended::There(failure))) => failure,
            None => {
                let unknown = format!("{name}_unknown");
                let asked_before = went.as_ref().err().and_then(Error::refusal);
                return Err(match asked_before {
                    Some(no) if no.code == unknown => {
                        refused(502, "source_write_unknown", &no.said)
                    }
                    Some(_) => match went {
                        Err(error) => error,
                        Ok(()) => away(Ok(()), ""),
                    },
                    None => away(went, "not asked: it was away just now"),
                });
            }
        };
        Err(match failure {
            Failure::Refused(no) => (*no).into(),
            Failure::Unfit(said) => {
                tracing::error!(source = name, said, "a source is not as was agreed");
                refused(502, "source_unfit", &said)
            }
            Failure::Unknown(said) if self.twice == Twice::Double => {
                tracing::error!(source = name, said, "nobody knows whether it was written");
                refused(502, "source_write_unknown", &said)
            }
            Failure::Away(said) | Failure::Again(said) | Failure::Unknown(said) => {
                away(went, &said)
            }
            Failure::Wrong(said) => anyhow!("the source {name}: {said}").into(),
        })
    }
}
