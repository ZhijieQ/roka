pub(crate) async fn said_of(
    begins: impl Future<Output = anyhow::Result<()>> + Send + 'static,
) -> String {
    match tokio::spawn(begins).await {
        Ok(began) => began.map_or_else(|no| format!("{no:#}"), |()| String::new()),
        Err(broke) => {
            let said = broke.into_panic();
            let whole = said.downcast_ref::<String>().cloned();
            whole.unwrap_or_else(|| {
                said.downcast_ref::<&str>()
                    .copied()
                    .unwrap_or("")
                    .to_owned()
            })
        }
    }
}

pub(crate) async fn none_begins<const N: usize>(all: [(roka::prelude::App, &str); N]) {
    for (app, why) in all {
        let said = said_of(async { roka::Program::described(app).await.map(drop) }).await;
        assert!(said.contains(why), "not {why:?}, but {said:?}");
    }
}

pub(crate) async fn none_begins_with_a_database<const N: usize>(
    all: [(roka::prelude::App, &str); N],
) {
    for (app, why) in all {
        let begins = async {
            drop(roka_testing::TestApp::start(app, &[]).await);
            Ok(())
        };
        let said = said_of(begins).await;
        assert!(said.contains(why), "not {why:?}, but {said:?}");
    }
}
