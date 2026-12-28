//! What the stores sell. Anybody sees what is published; the rest is seen by those who edit it.

use roka::prelude::*;

use crate::stores::{Published, STORE, Store};

pub const EDIT: Permission =
    Permission::new("products.edit", "Edit the products of a store").in_places(&[STORE]);

#[derive(Clone, Debug, Serialize, Schema, Record)]
pub struct Product {
    pub id: Id<Product>,
    pub store_id: Id<Store>,
    pub name: String,
    pub price: Money,
    pub stock: i32,
    pub published: bool,
    /// A picture of it, sent before (`POST /api/files`): it is the product's from when it is named here until another is.
    #[record(types = PICTURES)]
    pub photo_id: Option<Id<File>>,
    /// What the store paid for it: only for those who edit it.
    pub cost: Option<Money>,
    /// One more each time it is saved: who edits it says which he saw (`If-Match`).
    pub version: i64,
}

impl Resource for Product {
    const NAME: &'static str = "product";
    const TABLE: &'static str = "shop.products";

    fn places() -> Vec<PlaceColumn<Self>> {
        vec![STORE.in_column(Product::store_id)]
    }
    fn visible() -> Rule<Self> {
        Product::published.is(true).or(may(EDIT))
    }
    fn label() -> Option<Label<Self>> {
        Some(Product::name.into())
    }
    fn fields_seen() -> Vec<FieldRule<Self>> {
        vec![hidden(Product::cost, may(EDIT))]
    }
    fn version() -> Option<Column<Self, i64>> {
        Some(Product::version)
    }
}

/// What a picture of a product may be.
const PICTURES: &[&str] = &["image/jpeg", "image/png", "image/webp"];

pub fn module() -> Module {
    let products = Module::new("products").asks::<Ordered>();
    products.resource::<Product>().routes([
        list(
            "/api/products",
            PUBLIC,
            Listing::<Product>::new()
                .filter(Product::store_id)
                .group(Product::store_id)
                .filter(Product::price)
                .search(Product::name)
                .sort(Product::name)
                .sort(Product::price),
        ),
        get("/api/products/{id}", PUBLIC, read),
        post("/api/stores/{store}/products", EDIT, add)
            .refuses(&["price_not_positive"])
            .refuses(roka::files::ATTACHING),
        put("/api/products/{id}", EDIT, change)
            .refuses(&["price_not_positive"])
            .refuses(roka::files::ATTACHING),
        delete("/api/products/{id}", EDIT, remove),
    ])
}

#[derive(Deserialize, Schema)]
struct ProductInput {
    #[check(length = 1..=200)]
    name: String,
    price: Money,
    #[check(range = 0..=1_000_000)]
    stock: i32,
    published: bool,
    photo_id: Option<Id<File>>,
    cost: Option<Money>,
}

impl ProductInput {
    fn checked(self) -> Result<Self> {
        check(self.price.amount > 0, "price_not_positive")?;
        Ok(self)
    }
}

async fn read(db: Reader, Path(id): Path<Id<Product>>) -> Result<Json<Product>> {
    Ok(Json(db.find(id).await?))
}

async fn add(
    tx: Tx,
    Path(store): Path<Id<Store>>,
    Json(input): Json<ProductInput>,
) -> Result<Created<Product>> {
    tx.require(EDIT, STORE.at(store))?;
    let input = input.checked()?;
    let product = Product {
        id: tx.new_id(),
        store_id: store,
        name: input.name,
        price: input.price,
        stock: input.stock,
        published: input.published,
        photo_id: input.photo_id,
        cost: input.cost,
        version: 1,
    };
    tx.insert(&product).await?;
    tx.forget::<Published>(&store.to_string())?;
    Ok(Created(product))
}

/// Whether anybody ordered it: the orders know, which know the products, and these know nothing of orders.
pub struct Ordered {
    pub product: Id<Product>,
}

impl Question for Ordered {
    const NAME: &'static str = "products.ordered";
    type Answer = bool;
}

/// One that was never ordered goes; what it was is in the audit.
async fn remove(tx: Tx, Path(id): Path<Id<Product>>) -> Result<()> {
    let product = tx.lock(id, may(EDIT)).await?;
    let ordered = tx.ask(Ordered { product: id }).await?;
    check(!ordered, "product_ordered")?;
    tx.delete(&product).await
}

async fn change(
    tx: Tx,
    Path(id): Path<Id<Product>>,
    Json(input): Json<ProductInput>,
) -> Result<Json<Opened<Product>>> {
    let mut product = tx.lock(id, may(EDIT)).await?;
    let input = input.checked()?;
    product.name = input.name;
    product.price = input.price;
    product.stock = input.stock;
    product.published = input.published;
    product.photo_id = input.photo_id;
    product.cost = input.cost;
    tx.save(&mut product).await?;
    tx.forget::<Published>(&product.store_id.to_string())?;
    tx.open(id).await.map(Json)
}

/// Takes goods of a store out of its stock for somebody who orders them, and gives each with how many, at the price it has now.
/// All of them or none: what is gone is not sold twice.
pub(crate) async fn take(
    tx: &Tx,
    store: Id<Store>,
    wanted: &[(Id<Product>, i32)],
) -> Result<Vec<(Product, i32)>> {
    let ids: Vec<_> = wanted.iter().map(|(id, _)| *id).collect();
    let mut found = tx
        .unchecked("the stock goes with the order, whoever orders")
        .lock_all::<Product>(&ids)
        .await
        .if_missing("not_in_stock")?;
    let mut sold = Vec::with_capacity(wanted.len());
    for product in &mut found {
        let of_it = wanted.iter().filter(|(id, _)| *id == product.id);
        let quantity = of_it.map(|(_, quantity)| quantity).sum();
        let sells = product.store_id == store && product.published && product.stock >= quantity;
        check(sells, "not_in_stock")?;
        product.stock -= quantity;
        sold.push((product.clone(), quantity));
    }
    tx.save_all(&mut found).await?;
    Ok(sold)
}

/// What was taken is in the stock again.
pub(crate) async fn put_back(tx: &Tx, taken: &[(Id<Product>, i32)]) -> Result<()> {
    let ids: Vec<_> = taken.iter().map(|(id, _)| *id).collect();
    let mut found = tx
        .unchecked("the stock comes back from the order, whoever ends it")
        .lock_all::<Product>(&ids)
        .await?;
    for product in &mut found {
        let of_it = taken.iter().filter(|(id, _)| *id == product.id);
        product.stock += of_it.map(|(_, quantity)| quantity).sum::<i32>();
    }
    tx.save_all(&mut found).await
}
