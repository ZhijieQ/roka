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
pub const SETTINGS: Permission =
    Permission::new("orders.settings", "Change the settings of orders").in_places(&[STORE]);

/// Orders that were paid or came to nothing are put aside after so many days; none: they stay where they are.
pub const WARM_AFTER: Setting<Option<i64>> = Setting::new(
    "orders.warm_after_days",
    "Days until an order that was paid or came to nothing is put aside",
    || None,
)
.least(1)
.most(36_500)
.for_all();

/// Their lines are pressed after so many days; none: they stay as they are.
pub const COLD_AFTER: Setting<Option<i64>> = Setting::new(
    "orders.cold_after_days",
    "Days until the lines of an order that was put aside are pressed",
    || None,
)
.least(1)
.most(36_500)
.for_all();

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
    /// Who took the money of an order does not give it back.
    fn apart() -> &'static [(&'static str, &'static str)] {
        &[("payment", "refund")]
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
    /// Told with its name, to whom sees it: one that is no longer sold is seen by nobody but who edits it.
    pub product: Ref<Product>,
    pub quantity: i32,
    pub price: Money,
}

impl Part for Line {
    const TABLE: &'static str = "shop.order_lines";
    const OF: &'static str = "order_id";
    const ORDER_BY: &'static str = "product";
    type Of = Order;
}

fn listing() -> Listing<Order> {
    Listing::new()
        .filter(Order::store_id)
        .group(Order::store_id)
        .filter(Order::status)
        .filter(Order::placed_at)
        .sort(Order::placed_at)
        .view(
            "unpaid",
            Order::status.is(Status::Placed),
            [Order::placed_at.up()],
        )
        .exported("orders", 10_000)
}

pub fn module() -> Module {
    Module::new("orders")
        .with_app(|app| {
            app.inbound(payments())
                .words(include_str!("orders.json"))
        })
        .resource::<Order>()
        .part_of_each::<Line>("lines")
        .answers(ordered)
        .notices(&["shop.order_paid"])
        // Whoever takes payments in its store, until it is paid or cancelled.
        .reminder(
            Reminder::new("shop.order_unpaid", Order::status.is(Status::Placed), paying())
                .with(|order| json!({"order": order.id, "at": Text::moment(order.placed_at)}))
                .link(|order| format!("/orders/{}", order.id))
                .again(Length::WorkingDays(1, None)),
        )
        .routes([
            list(
                "/api/orders",
                SIGNED_IN,
                listing(),
            )
            .for_assistants("The orders the person sees: his own, and those of the stores he works in. Filter by store_id, status, placed_at; not for products."),
            get("/api/orders/by-status", SIGNED_IN, by_status),
            get("/api/orders/{id}", SIGNED_IN, read)
                .for_assistants("One order with its lines, by its id, where the person sees it."),
            get("/api/orders/{id}/phone", SIGNED_IN, phone).confirmed(),
            post("/api/orders", SIGNED_IN, place)
                .refuses(&["not_in_stock", "nothing_ordered", "several_currencies"])
                .refuses(&[Code::new("too_many_items").tells::<i32>("most")])
                .asks::<PlaceOrder>(),
            operation("/api/orders/{id}", cancelling, cancel)
                .for_assistants("Cancels one of the person's own orders that is not paid yet. Not for refunds of paid ones."),
            put("/api/orders/{id}/address", SIGNED_IN, readdress)
                .for_assistants("Sends one of the person's own orders somewhere else, as long as it is not paid."),
            operation("/api/orders/{id}", paying, take_payment),
            operation("/api/orders/{id}", refunding, refund),
        ])
        // What the page he begins at shows of them, each for who asks: his own, and those of the stores he works in.
        .glance(Glance::count("orders.unpaid", SIGNED_IN, listing(), "view=unpaid"))
        .glance(Glance::first("orders.oldest", SIGNED_IN, listing(), "view=unpaid", 5))
        .task::<SendReceipt>()
        .settings_by(SETTINGS)
        .setting(&MOST_ITEMS)
        .setting(&WARM_AFTER)
        .goes_warm(Order::placed_at, &WARM_AFTER, || {
            not(Order::status.is(Status::Placed))
        })
        .setting(&COLD_AFTER)
        .goes_cold(Order::placed_at, &COLD_AFTER)
        .may_be_pressed("shop.order_lines", "what they come to stands in the order")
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

#[derive(Serialize, Deserialize, Schema, Fields)]
struct PlaceOrder {
    store_id: Id<Store>,
    #[check(items = 1..=100)]
    lines: Vec<WantedLine>,
    #[check(length = 1..=500)]
    address: String,
    #[check(length = 1..=30)]
    phone: Option<String>,
}

#[derive(Serialize, Deserialize, Schema, Fields)]
struct WantedLine {
    product_id: Id<Product>,
    #[check(range = 1..=1000)]
    quantity: i32,
}

impl Asks for PlaceOrder {
    type Of = New;
    async fn form(form: &mut Form<Self>, _: &New, db: &Reader) -> Result<()> {
        form.among(PlaceOrder::store_id, anyone());
        // What there is to order, and how much of it, is another in every store.
        let Some(store) = form.given(PlaceOrder::store_id) else {
            form.each(PlaceOrder::lines, |line| {
                line.among(WantedLine::product_id, nobody());
            });
            return Ok(());
        };
        let most = most_items(db, store).await?;
        form.each(PlaceOrder::lines, |line| {
            let sold = Product::store_id.is(store);
            line.among(
                WantedLine::product_id,
                sold.and(Product::published.is(true)),
            )
            .most(WantedLine::quantity, most)
            .usual(WantedLine::quantity, 1);
        });
        Ok(())
    }
}

async fn most_items(db: &Reader, store: Id<Store>) -> Result<i32> {
    db.setting(&MOST_ITEMS, Some(STORE.at(store))).await
}

async fn place(tx: Tx, Json(input): Json<PlaceOrder>) -> Result<Created<OrderWithLines>> {
    tx.fits(&input).await?;
    let most = most_items(&tx, input.store_id).await?;
    check(
        input.lines.iter().map(|l| l.quantity).sum::<i32>() <= most,
        "too_many_items",
    )
    .with("most", most)?;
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
            product: product.id.into(),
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

async fn cancel(tx: &Tx, order: &mut Order) -> Result<()> {
    order.status = Status::Cancelled;
    put_back(tx, order.id).await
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
) -> Result<Json<Opened<Order>>> {
    let mut order = tx.lock(id, readdressing()).await?;
    order.address = input.address;
    if let Some(reason) = input.reason {
        tx.note("reason", reason);
    }
    tx.save(&mut order).await?;
    tx.open(id).await.map(Json)
}

/// Whether anybody ordered a product, whoever may see the order.
async fn ordered(db: Reader, asked: Arc<Ordered>) -> Result<bool> {
    db.unchecked("whether anybody ordered it, whoever may see the order")
        .exists::<Order>(having(Line::product.is(asked.product)))
        .await
}

async fn take_payment(tx: &Tx, order: &mut Order) -> Result<()> {
    let id = order.id;
    order.status = Status::Paid;
    order.paid_at = Some(tx.now());
    tx.enqueue(SendReceipt { order: id })?;
    let paid = Notice::words("shop.order_paid", json!({"order": id})).link(format!("/orders/{id}"));
    tx.notify(order.customer_id, paid.about(id))
}

/// The payment provider says an order was paid, signed as Standard Webhooks has it; done as the account the shop gives it, which
/// may take payments in the stores it serves.
fn payments() -> Inbound {
    Inbound::new("payments", Verify::StandardWebhooks, paid_elsewhere)
}

#[derive(Deserialize)]
struct PaidElsewhere {
    order: Id<Order>,
}

/// The same message comes to this once, however often it is sent; that this order was paid may be said in several, and one may be late.
async fn paid_elsewhere(tx: Tx, got: Received) -> Result<()> {
    let said: PaidElsewhere = got.json()?;
    let mut order = tx.lock(said.order, may(TAKE_PAYMENT)).await?;
    if order.paid_at.is_some() {
        // It is known already, whatever became of the order since: nothing new, and nothing for a person to look at.
        return tx.unchanged(&order);
    }
    // Cancelled meanwhile, somebody has to give the money back: refused, it waits for him.
    check(order.status == Status::Placed, "order_not_open")?;
    take_payment(&tx, &mut order).await?;
    tx.save(&mut order).await
}

async fn refund(tx: &Tx, order: &mut Order) -> Result<()> {
    order.status = Status::Refunded;
    put_back(tx, order.id).await
}

/// The goods of an order that comes to nothing are in the store again.
async fn put_back(tx: &Tx, id: Id<Order>) -> Result<()> {
    let lines = tx.parts_of::<Line>(id).await?;
    let back: Vec<_> = lines.iter().map(|l| (l.product.id, l.quantity)).collect();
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
