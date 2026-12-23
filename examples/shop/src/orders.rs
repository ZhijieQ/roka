//! Orders: placed by a customer, paid at the store, cancelled before that, refunded after.

use std::sync::Arc;

use roka::{
    hooks::{Inbound, Received, Verify},
    prelude::*,
};

use crate::{
    products::{self, Ordered, Product},
    stores::{STORE, Store},
};

pub const VIEW: Permission =
    Permission::new("orders.view", "See the orders of a store").in_places(&[STORE]);
pub const TAKE_PAYMENT: Permission =
    Permission::new("orders.take_payment", "Say that an order was paid").in_places(&[STORE]);
pub const SHIP: Permission =
    Permission::new("orders.ship", "Send what was ordered").in_places(&[STORE]);
pub const REFUND: Permission =
    Permission::new("orders.refund", "Give the money of an order back").in_places(&[STORE]);

/// Cancelled orders go after so many days; none: they stay.
pub const KEEP_CANCELLED: Setting<Option<i64>> = Setting::new(
    "orders.keep_cancelled_days",
    "Days a cancelled order is kept",
    || None,
)
.least(1);

/// A store can have less.
pub const MOST_ITEMS: Setting<i32> =
    Setting::new("orders.most_items", "Most items in one order", || 50)
        .least(1)
        .most(1000);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
pub enum Status {
    Placed,
    Cancelled,
    Paid,
    Refunded,
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
pub struct Order {
    pub id: Id<Order>,
    pub customer_id: Id<Account>,
    pub store_id: Id<Store>,
    pub status: Status,
    pub total: Money,
    pub placed_at: Timestamp,
    pub paid_at: Option<Timestamp>,
    /// Where it goes: whole for the customer and who sends it, covered for the others in the store.
    #[record(personal)]
    pub address: String,
    /// To call about it: sealed in the database, asked for by itself.
    #[record(personal)]
    pub phone: Option<Sealed>,
}

impl Resource for Order {
    const NAME: &'static str = "order";
    const TABLE: &'static str = "shop.orders";

    fn owner() -> Option<OwnerColumn<Self>> {
        Some(Order::customer_id.into())
    }
    fn subject() -> Option<OwnerColumn<Self>> {
        Some(Order::customer_id.into())
    }
    fn places() -> Vec<PlaceColumn<Self>> {
        vec![STORE.in_column(Order::store_id)]
    }
    /// The customer sees his own; whoever works in the store, those of the store.
    fn visible() -> Rule<Self> {
        owned().or(may(VIEW))
    }
    fn fields_seen() -> Vec<FieldRule<Self>> {
        vec![covered(Order::address, owned().or(may(SHIP)))]
    }
    fn operations() -> Vec<Operation<Self>> {
        vec![cancelling(), readdressing(), paying(), refunding()]
    }
    /// Who works in the store sees who did what; the customer sees how his order stands, not who in the store did it.
    fn history() -> Option<Rule<Self>> {
        Some(may(VIEW))
    }
}

/// What the customer may do as long as it is not paid.
fn while_open(name: &'static str, who: Rule<Order>) -> Operation<Order> {
    Operation::new(name, who).when(Order::status.is(Status::Placed), "order_not_open")
}
fn cancelling() -> Operation<Order> {
    while_open("cancel", owned())
}
fn readdressing() -> Operation<Order> {
    while_open("address", owned())
}
fn paying() -> Operation<Order> {
    while_open("payment", may(TAKE_PAYMENT))
}
fn refunding() -> Operation<Order> {
    Operation::new("refund", may(REFUND)).needs(Order::status.is(Status::Paid), "order_not_paid")
}

/// One product of an order, at the price it had.
#[derive(Clone, Debug, Serialize, Schema, Record)]
pub struct Line {
    pub order_id: Id<Order>,
    pub product_id: Id<Product>,
    pub quantity: i32,
    pub price: Money,
}

impl Part for Line {
    const TABLE: &'static str = "shop.order_lines";
    const OF: &'static str = "order_id";
    const ORDER_BY: &'static str = "product_id";
    type Of = Order;
}

pub fn module() -> Module {
    Module::new("orders")
        .resource::<Order>()
        .part::<Line>()
        .answers(ordered)
        .notices(&["shop.order_paid"])
        .routes([
            list(
                "/api/orders",
                SIGNED_IN,
                Listing::<Order>::new()
                    .filter(Order::store_id)
                    .filter(Order::status)
                    .filter(Order::placed_at)
                    .sort(Order::placed_at)
                    .exported("orders", 10_000),
            )
            .for_assistants("The orders the person sees: his own, and those of the stores he works in. Filter by store_id, status, placed_at; not for products."),
            get("/api/orders/by-status", SIGNED_IN, by_status),
            get("/api/orders/{id}", SIGNED_IN, read)
                .for_assistants("One order with its lines, by its id, where the person sees it."),
            get("/api/orders/{id}/phone", SIGNED_IN, phone).confirmed(),
            post("/api/orders", SIGNED_IN, place).refuses(&["not_in_stock", "nothing_ordered", "several_currencies", "too_many_items"]),
            post("/api/orders/{id}/cancel", SIGNED_IN, cancel)
                .for_assistants("Cancels one of the person's own orders that is not paid yet. Not for refunds of paid ones."),
            put("/api/orders/{id}/address", SIGNED_IN, readdress)
                .for_assistants("Sends one of the person's own orders somewhere else, as long as it is not paid."),
            post("/api/orders/{id}/payment", TAKE_PAYMENT, take_payment),
            post("/api/orders/{id}/refund", REFUND, refund),
        ])
        .task::<SendReceipt>()
        .setting(&MOST_ITEMS)
        .setting(&KEEP_CANCELLED)
        .keep(Order::placed_at, &KEEP_CANCELLED, || {
            Order::status.is(Status::Cancelled)
        })
}

#[derive(Serialize, Schema)]
struct OrderWithLines {
    order: Order,
    lines: Vec<Line>,
}

/// The same, opened: with what may be done with the order.
#[derive(Serialize, Schema)]
struct OrderOpened {
    order: Opened<Order>,
    lines: Vec<Line>,
}

/// How many orders of each status the person sees: a report, read where reports are.
#[derive(Serialize, Schema, Record)]
struct Counted {
    status: Status,
    orders: i64,
}

#[derive(Serialize, Schema)]
struct ByStatus {
    statuses: Vec<Counted>,
}

async fn by_status(db: Report) -> Result<Json<ByStatus>> {
    let statuses = db
        .all_visible::<Counted>(
            "SELECT status, count(*) AS orders FROM shop.orders WHERE {visible:order} GROUP BY status ORDER BY status",
            &[],
        )
        .await?;
    Ok(Json(ByStatus { statuses }))
}

async fn read(db: Reader, Path(id): Path<Id<Order>>) -> Result<Json<OrderOpened>> {
    let order = db.open(id).await?;
    let lines = db.parts_of::<Line>(id).await?;
    Ok(Json(OrderOpened { order, lines }))
}

#[derive(Deserialize, Schema)]
struct PlaceOrder {
    store_id: Id<Store>,
    #[check(items = 1..=100)]
    lines: Vec<WantedLine>,
    #[check(length = 1..=500)]
    address: String,
    #[check(length = 1..=30)]
    phone: Option<String>,
}

#[derive(Deserialize, Schema)]
struct WantedLine {
    product_id: Id<Product>,
    #[check(range = 1..=1000)]
    quantity: i32,
}

async fn place(tx: Tx, Json(input): Json<PlaceOrder>) -> Result<Created<OrderWithLines>> {
    let most = tx
        .setting(&MOST_ITEMS, Some(STORE.at(input.store_id)))
        .await?;
    check(
        input.lines.iter().map(|l| l.quantity).sum::<i32>() <= most,
        "too_many_items",
    )?;
    let id = tx.new_id::<Order>();
    let wanted: Vec<_> = input
        .lines
        .iter()
        .map(|l| (l.product_id, l.quantity))
        .collect();
    let sold = products::take(&tx, input.store_id, &wanted).await?;
    let lines: Vec<Line> = sold
        .into_iter()
        .map(|(product, quantity)| Line {
            order_id: id,
            product_id: product.id,
            quantity,
            price: product.price,
        })
        .collect();
    let order = Order {
        id,
        customer_id: tx.account()?,
        store_id: input.store_id,
        status: Status::Placed,
        total: total(&lines)?,
        placed_at: tx.now(),
        paid_at: None,
        address: input.address,
        phone: input
            .phone
            .map(|p| tx.seal(Order::phone, id, &p))
            .transpose()?,
    };
    tokio::try_join!(tx.insert(&order), tx.insert_parts(&lines))?;
    Ok(Created(OrderWithLines { order, lines }))
}

fn total(lines: &[Line]) -> Result<Money> {
    let mut sum: Option<Money> = None;
    for line in lines {
        let amount = line
            .price
            .times(line.quantity.into(), std::num::NonZeroU32::MIN)?;
        sum = Some(match sum {
            None => amount,
            Some(sum) => sum.add(&amount).map_err(|_| refuse("several_currencies"))?,
        });
    }
    sum.ok_or_else(|| refuse("nothing_ordered"))
}

#[derive(Serialize, Schema)]
struct Phone {
    phone: Option<String>,
}

/// For the customer and who sends it; that it was asked for is in the audit.
async fn phone(db: Reader, Path(id): Path<Id<Order>>) -> Result<Json<Phone>> {
    let phone = db.reveal(Order::phone, id, owned().or(may(SHIP))).await?;
    Ok(Json(Phone { phone }))
}

async fn cancel(tx: Tx, Path(id): Path<Id<Order>>) -> Result<Json<Order>> {
    let mut order = tx.lock(id, cancelling()).await?;
    order.status = Status::Cancelled;
    put_back(&tx, id).await?;
    tx.save(&mut order).await?;
    Ok(Json(order))
}

#[derive(Deserialize, Schema)]
struct NewAddress {
    #[check(length = 1..=300)]
    address: String,
    /// Kept with what was done, for who reads the history of the order.
    #[check(length = 1..=300)]
    reason: Option<String>,
}

/// The customer sends it elsewhere, as long as it is not paid.
async fn readdress(
    tx: Tx,
    Path(id): Path<Id<Order>>,
    Json(input): Json<NewAddress>,
) -> Result<Json<Order>> {
    let mut order = tx.lock(id, readdressing()).await?;
    order.address = input.address;
    if let Some(reason) = input.reason {
        tx.note("reason", reason);
    }
    tx.save(&mut order).await?;
    Ok(Json(order))
}

/// Whether anybody ordered a product, whoever may see the order.
async fn ordered(db: Reader, asked: Arc<Ordered>) -> Result<bool> {
    db.unchecked("whether anybody ordered it, whoever may see the order")
        .exists::<Order>(having(Line::product_id.is(asked.product)))
        .await
}

async fn take_payment(tx: Tx, Path(id): Path<Id<Order>>) -> Result<Json<Order>> {
    paid(&tx, id).await.map(Json)
}

async fn paid(tx: &Tx, id: Id<Order>) -> Result<Order> {
    let mut order = tx.lock(id, paying()).await?;
    order.status = Status::Paid;
    order.paid_at = Some(tx.now());
    tx.save(&mut order).await?;
    tx.enqueue(SendReceipt { order: id })?;
    let paid = Notice::words("shop.order_paid", json!({"order": id})).link(format!("/orders/{id}"));
    tx.notify(order.customer_id, paid.about(id))?;
    Ok(order)
}

/// The payment provider says an order was paid, signed as Standard Webhooks has it; done as the account the shop gives it, which
/// may take payments in the stores it serves.
pub fn payments() -> Inbound {
    Inbound::new("payments", Verify::StandardWebhooks, paid_elsewhere)
}

#[derive(Deserialize)]
struct PaidElsewhere {
    order: Id<Order>,
}

async fn paid_elsewhere(tx: Tx, got: Received) -> Result<()> {
    let said: PaidElsewhere = got.json()?;
    paid(&tx, said.order).await.map(drop)
}

async fn refund(tx: Tx, Path(id): Path<Id<Order>>) -> Result<Json<Order>> {
    let mut order = tx.lock(id, refunding()).await?;
    order.status = Status::Refunded;
    put_back(&tx, id).await?;
    tx.save(&mut order).await?;
    Ok(Json(order))
}

/// The goods of an order that comes to nothing are in the store again.
async fn put_back(tx: &Tx, id: Id<Order>) -> Result<()> {
    let lines = tx.parts_of::<Line>(id).await?;
    let back: Vec<_> = lines.iter().map(|l| (l.product_id, l.quantity)).collect();
    products::put_back(tx, &back).await
}

/// Done after the payment is committed, and again if the mail server is away.
#[derive(Serialize, Deserialize)]
struct SendReceipt {
    order: Id<Order>,
}

impl Task for SendReceipt {
    const NAME: &'static str = "orders.send_receipt";

    async fn run(self, job: Job) -> Result<()> {
        let id = self.order;
        job.finish(|tx| async move {
            let order: Order = tx.find(id).await?;
            let with = json!({"order": id, "amount": order.total.amount, "currency": order.total.currency});
            let mail = Mail::to_account(
                order.customer_id,
                Text::words("shop.receipt.subject", with.clone()),
                Text::words("shop.receipt.text", with),
            );
            tx.mail(mail.html_of_text())
        })
        .await
    }
}
