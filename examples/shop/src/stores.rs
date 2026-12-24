//! The stores, and who works in them.

use roka::{MANAGE_SETTINGS, permissions::MANAGE_GRANTS, prelude::*};

use crate::{
    orders,
    products::{self, Product},
};

/// Somebody can work in one store and not in another.
pub const STORE: Place = Place::new("store");

pub const MANAGER: Role = Role::new(
    "store_manager",
    "Store manager",
    &[
        products::EDIT,
        orders::VIEW,
        orders::TAKE_PAYMENT,
        orders::REFUND,
        orders::SHIP,
        MANAGE_GRANTS,
        MANAGE_SETTINGS,
    ],
);
pub const CLERK: Role = Role::new(
    "store_clerk",
    "Store clerk",
    &[products::EDIT, orders::VIEW, orders::TAKE_PAYMENT],
);

#[derive(Clone, Debug, Serialize, Schema, Record)]
pub struct Store {
    pub id: Id<Store>,
    pub name: String,
    pub opened_at: Timestamp,
}

impl Resource for Store {
    const NAME: &'static str = "store";
    const TABLE: &'static str = "shop.stores";

    fn places() -> Vec<PlaceColumn<Self>> {
        vec![STORE.in_column(Store::id)]
    }
    fn visible() -> Rule<Self> {
        anyone()
    }
    fn label() -> Option<Label<Self>> {
        Some(Store::name.into())
    }
}

pub fn module() -> Module {
    Module::new("stores")
        .resource::<Store>()
        .place(STORE)
        .role(MANAGER)
        .role(CLERK)
        .routes([
            list(
                "/api/stores",
                PUBLIC,
                Listing::<Store>::new()
                    .search(Store::name)
                    .sort(Store::name),
            ),
            get("/api/stores/{id}", PUBLIC, read),
            post("/api/stores", SIGNED_IN, open),
        ])
}

#[derive(Deserialize, Schema)]
struct OpenStore {
    #[check(length = 1..=80)]
    name: String,
}

/// Whoever opens a store manages it.
async fn open(tx: Tx, Json(input): Json<OpenStore>) -> Result<Created<Store>> {
    let store = Store {
        id: tx.new_id(),
        name: input.name,
        opened_at: tx.now(),
    };
    tx.insert(&store).await?;
    tx.grant(tx.account()?, &MANAGER, STORE.at(store.id))
        .await?;
    Ok(Created(store))
}

/// How many products a store has published: asked on every page of a store, changed seldom.
pub struct Published;

impl Cached for Published {
    type Value = i64;
    const NAME: &'static str = "stores.published";
    /// Where there is a service beside the instances (APP_CACHE_URL), one instance reads it for all.
    const SHARED_FOR: Option<std::time::Duration> = Some(std::time::Duration::from_mins(10));
}

#[derive(Serialize, Schema)]
struct StoreSeen {
    store: Store,
    /// How many products it has published.
    products: i64,
}

async fn read(db: Reader, Path(id): Path<Id<Store>>) -> Result<Json<StoreSeen>> {
    let store = db.find(id).await?;
    let products = db
        .cached::<Published, _, _>(&id.to_string(), || {
            let db = db.clone();
            async move {
                db.unchecked("how many products a store has out is shown to all")
                    .count(Product::store_id.is(id).and(Product::published.is(true)))
                    .await
            }
        })
        .await?;
    Ok(Json(StoreSeen { store, products }))
}
