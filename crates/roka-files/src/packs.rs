//! What is pressed lies in the second place too, in packs: how it goes there and is read.

use std::{collections::BTreeMap, sync::Arc};

use anyhow::Context as _;
use futures_util::{TryStreamExt, future::BoxFuture};
use roka_core::{
    Context,
    packs::{Lacks, Outside, PACK, Packs},
};

use crate::{Coming, Files, Place, cold};

/// The second place, for packs, where there is one.
pub fn outside(files: &Arc<Files>) -> Option<Packs> {
    files.cold()?;
    Some(Packs(Box::new(Second(files.clone()))))
}

struct Second(Arc<Files>);

async fn all(mut coming: Coming, length: u64) -> std::io::Result<Vec<u8>> {
    let mut all = Vec::with_capacity(usize::try_from(length).unwrap_or_default());
    while let Some(some) = coming.try_next().await? {
        all.extend_from_slice(&some);
    }
    Ok(all)
}

impl Second {
    fn place(&self) -> anyhow::Result<&Place> {
        self.0.cold().context("there is no second place")
    }
    /// Where one is looked for: where they are, then where they were before all was copied there ([`crate::moving`]).
    fn places(&self) -> impl Iterator<Item = &Place> {
        let before = self
            .0
            .before()
            .filter(|(name, _)| *name == "APP_FILES_COLD");
        self.0
            .cold()
            .into_iter()
            .chain(before.map(|(_, place)| place))
    }
    /// Only a place that is there and the one it was can say that it has not got it.
    async fn size_of(&self, name: &str) -> Result<u64, Lacks> {
        let mut lacks = None;
        for place in self.places() {
            match place.size(name).await {
                Ok(Some(size)) => return Ok(size),
                Ok(None) if cold::is_marked(place).await => {
                    lacks = lacks.or(Some(Lacks::Missing));
                }
                Ok(None) | Err(_) => lacks = Some(Lacks::Away),
            }
        }
        Err(lacks.unwrap_or(Lacks::Away))
    }
}

impl Outside for Second {
    fn answers<'a>(&'a self, cx: &'a Context) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async move { cold::is_that(self.place()?, cold::some_there(cx).await?).await })
    }
    /// The one before of the same name goes where they were too; where that does not answer, once it is cleared.
    fn put<'a>(&'a self, name: &'a str, bytes: Vec<u8>) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            self.place()?.put(name, crate::whole(bytes)).await?;
            for before in self.places().skip(1) {
                if let Err(error) = before.remove(name).await {
                    let place = before.called();
                    tracing::warn!(
                        error = format!("{error:#}"),
                        pack = name,
                        place,
                        "an earlier one stays until the place is cleared"
                    );
                }
            }
            Ok(())
        })
    }
    fn part<'a>(
        &'a self,
        name: &'a str,
        from: u64,
        length: u64,
    ) -> BoxFuture<'a, Result<Vec<u8>, Lacks>> {
        Box::pin(async move {
            let to = (from + length).saturating_sub(1);
            for place in self.places() {
                let read = async {
                    let coming = place.get_part(name, from, to).await?;
                    Ok::<_, anyhow::Error>(all(coming, length).await?)
                };
                match read.await {
                    Ok(bytes) => return Ok(bytes),
                    Err(error) => tracing::error!(
                        error = format!("{error:#}"),
                        pack = name,
                        place = place.called(),
                        "a pack of what is old was not read"
                    ),
                }
            }
            Err(self.size_of(name).await.err().unwrap_or(Lacks::Away))
        })
    }
    fn size<'a>(&'a self, name: &'a str) -> BoxFuture<'a, Result<u64, Lacks>> {
        Box::pin(self.size_of(name))
    }
    fn remove<'a>(&'a self, name: &'a str) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            for place in self.places() {
                place.remove(name).await?;
            }
            Ok(())
        })
    }
    fn list(&self) -> BoxFuture<'_, anyhow::Result<Vec<(String, u64)>>> {
        Box::pin(async move {
            let mut all = BTreeMap::new();
            // One that is only where they were is asked for by itself where that cannot be listed.
            for before in self.places().skip(1) {
                all.extend(before.list(PACK).await.unwrap_or_default());
            }
            all.extend(self.place()?.list(PACK).await?);
            Ok(all.into_iter().collect())
        })
    }
}
