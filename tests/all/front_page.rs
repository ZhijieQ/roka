use roka::prelude::*;
use roka::sources::{MayWrite, Source};

const STOCK: Source<MayWrite> =
    Source::postgres("stock", "STOCK_URL", "The database of the warehouse").may_write();
const BOOKS: Source = Source::mysql(
    "books",
    "BOOKS_URL",
    "The books of the firm, only looked at",
);

pub fn app() -> App {
    App::new("shop", "1.0.0").source(STOCK).source(BOOKS)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_databases_of_the_front_page_are_simulated_in_a_system_for_trying() {
    let app = roka_testing::TestApp::start(app(), &[("APP_SYSTEM", "develop")]).await;
    let all = app.admin().await.get("/api/outside").await.ok();
    for name in ["stock", "books"] {
        let one = all
            .as_array()
            .and_then(|all| all.iter().find(|one| one["name"] == name))
            .unwrap_or_else(|| panic!("{name} is not among {all}"));
        assert_eq!(one["simulated"], true, "{one}");
    }
}
