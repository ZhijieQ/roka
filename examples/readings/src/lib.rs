//! Sites with sensors. A device at a site reports readings, many at once; whoever watches the site sees the latest as they come.
//! A site may be within another: whoever watches a plant watches its halls, and what is set for the plant counts for them.

use roka::prelude::*;
// What makes the features of the libraries the same for every build; nothing of it is called.
use roka_hack as _;

pub const SITE: Place = Place::new("site");

pub const MANAGE: Permission =
    Permission::new("sites.manage", "Set up sites and their sensors").in_places(&[SITE]);
pub const WATCH: Permission =
    Permission::new("sites.watch", "See the readings of a site").in_places(&[SITE]);
pub const REPORT: Permission =
    Permission::new("readings.report", "Report readings of a site").in_places(&[SITE]);

/// Readings older than this go, every night.
pub const KEEP_DAYS: Setting<i64> =
    Setting::new("readings.keep_days", "Days a reading is kept", || 365).least(1);

/// For the account of a device.
pub const DEVICE: Role = Role::new("device", "Device", &[REPORT]);
pub const WATCHER: Role = Role::new("watcher", "Watcher", &[WATCH]);
pub const MANAGER: Role = Role::new("manager", "Manager", &[MANAGE, WATCH]);
/// Says who watches where.
pub const KEEPER: Role = Role::new(
    "keeper",
    "Keeper",
    &[WATCH, roka::permissions::MANAGE_GRANTS],
);

/// Where what devices report is told to others as well (a warehouse of data), where it is.
pub const FORWARD: EnvSetting = EnvSetting::new(
    "READINGS_FORWARD_TOPIC",
    "The topic of APP_STREAMS_URL that hears how many readings each site reported. Left out, nobody is told.",
)
.optional();

/// The whole system, for `main` and for the tests.
pub fn app() -> App {
    App::new("readings", env!("CARGO_PKG_VERSION"))
        .setting(FORWARD)
        .migrations(migrations!("migrations"))
        .module(module())
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
pub struct Site {
    pub id: Id<Site>,
    pub within_id: Option<Id<Site>>,
    pub name: String,
}

impl Resource for Site {
    const NAME: &'static str = "site";
    const TABLE: &'static str = "readings.sites";

    fn places() -> Vec<PlaceColumn<Self>> {
        vec![SITE.in_column(Site::id)]
    }
    fn visible() -> Rule<Self> {
        may(WATCH).or(may(MANAGE))
    }
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
pub struct Sensor {
    pub id: Id<Sensor>,
    pub site_id: Id<Site>,
    pub name: String,
    pub unit: String,
}

fn module() -> Module {
    Module::new("sites")
        .resource::<Site>()
        .nested_place(SITE, "SELECT id, within_id FROM readings.sites")
        .role(DEVICE)
        .role(WATCHER)
        .role(MANAGER)
        .role(KEEPER)
        .setting(&KEEP_DAYS)
        .round(Round::at(
            When::Daily(Time::constant(3, 0, 0, 0)),
            "readings.forget_old",
            forget_old,
        ))
        .routes([
            list(
                "/api/sites",
                SIGNED_IN,
                Listing::<Site>::new().sort(Site::name),
            ),
            post("/api/sites", MANAGE, add_site),
            put("/api/sites/{id}", MANAGE, change_site).refuses(&["site_within_itself"]),
            post("/api/sites/{id}/sensors", MANAGE, add_sensor),
            post("/api/sites/{id}/readings", REPORT, report)
                .refuses(&["sensor_unknown"])
                .repeatable("a reading that is there already is left as it is")
                .unaudited("thousands a minute"),
            get("/api/sites/{id}/latest", WATCH, latest).live(),
            get("/api/sensors/{id}/readings", SIGNED_IN, history),
        ])
}

#[derive(Deserialize, Schema)]
struct NewSite {
    #[check(length = 1..=100)]
    name: String,
    /// The site it is within; none for one that stands alone.
    within_id: Option<Id<Site>>,
}

/// Where it is within one, by who sets up that one; else by who sets up sites everywhere.
fn may_put_in(tx: &Tx, within: Option<Id<Site>>) -> Result<()> {
    match within {
        Some(within) => tx.require(MANAGE, SITE.at(within)),
        None => tx.require_everywhere(MANAGE),
    }
}

async fn add_site(tx: Tx, Json(input): Json<NewSite>) -> Result<Created<Site>> {
    may_put_in(&tx, input.within_id)?;
    let site = Site {
        id: tx.new_id(),
        within_id: input.within_id,
        name: input.name,
    };
    tx.insert(&site).await?;
    tx.places_moved();
    Ok(Created(site))
}

/// Renames it, or moves it within another: what is within it goes along.
async fn change_site(
    tx: Tx,
    Path(id): Path<Id<Site>>,
    Json(input): Json<NewSite>,
) -> Result<Json<Opened<Site>>> {
    let mut site = tx.lock(id, may(MANAGE)).await?;
    if site.within_id != input.within_id {
        may_put_in(&tx, site.within_id)?;
        may_put_in(&tx, input.within_id)?;
        if let Some(within) = input.within_id {
            check(
                tx.may_lie_within(SITE.at(id), within).await?,
                "site_within_itself",
            )?;
        }
        tx.places_moved();
    }
    site.within_id = input.within_id;
    site.name = input.name;
    tx.save(&mut site).await?;
    tx.open(id).await.map(Json)
}

#[derive(Deserialize, Schema)]
struct NewSensor {
    #[check(length = 1..=100)]
    name: String,
    #[check(length = 1..=20)]
    unit: String,
}

async fn add_sensor(
    tx: Tx,
    Path(site): Path<Id<Site>>,
    Json(input): Json<NewSensor>,
) -> Result<Created<Sensor>> {
    tx.require(MANAGE, SITE.at(site))?;
    let sensor = Sensor {
        id: tx.new_id(),
        site_id: site,
        name: input.name,
        unit: input.unit,
    };
    tx.insert_rows("readings.sensors", std::slice::from_ref(&sensor))
        .await?;
    Ok(Created(sensor))
}

#[derive(Deserialize, Schema)]
struct Report {
    #[check(items = 1..=10_000)]
    readings: Vec<NewReading>,
}

#[derive(Deserialize, Schema)]
struct NewReading {
    sensor_id: Id<Sensor>,
    at: Timestamp,
    value: f64,
}

#[derive(Serialize, Schema)]
struct Reported {
    /// How many were not there before.
    added: u64,
}

async fn report(
    tx: Tx,
    Path(site): Path<Id<Site>>,
    Json(input): Json<Report>,
) -> Result<Json<Reported>> {
    tx.require(REPORT, SITE.at(site))?;
    let all = &input.readings;
    let sensors: Vec<_> = all.iter().map(|r| r.sensor_id).collect();
    let times: Vec<_> = all.iter().map(|r| r.at).collect();
    let values: Vec<_> = all.iter().map(|r| r.value).collect();
    let all_here: bool = tx
        .scalar(
            "SELECT NOT EXISTS (SELECT FROM unnest($2::uuid[]) AS sent (id) LEFT JOIN readings.sensors s ON s.id = sent.id AND s.site_id = $1 WHERE s.id IS NULL)",
            &[&site, &sensors],
        )
        .await?;
    check(all_here, "sensor_unknown")?;
    let columns: &[&(dyn ToSql + Sync)] = &[&sensors, &times, &values];
    let (added, _) = tokio::try_join!(
        tx.execute(
            "INSERT INTO readings.readings (sensor_id, at, value) SELECT * FROM unnest($1::uuid[], $2::timestamptz[], $3::float8[]) ON CONFLICT DO NOTHING",
            columns,
        ),
        tx.execute(
            "INSERT INTO readings.latest (sensor_id, at, value)
             SELECT DISTINCT ON (sensor_id) * FROM unnest($1::uuid[], $2::timestamptz[], $3::float8[]) AS new (sensor_id, at, value) ORDER BY sensor_id, at DESC
             ON CONFLICT (sensor_id) DO UPDATE SET at = excluded.at, value = excluded.value WHERE excluded.at > latest.at",
            columns,
        ),
    )?;
    tx.changed(SITE.at(site));
    if let Some(topic) = tx.env(&FORWARD)? {
        tx.say(
            &topic,
            &site.to_string(),
            json!({"site": site, "sent": all.len(), "added": added, "at": tx.now()}),
        )?;
    }
    Ok(Json(Reported { added }))
}

#[derive(Serialize, Schema, Record)]
struct Latest {
    sensor_id: Id<Sensor>,
    name: String,
    unit: String,
    at: Option<Timestamp>,
    value: Option<f64>,
}

/// Asked for as an event stream it is sent again whenever a device has reported.
async fn latest(db: Reader, Path(site): Path<Id<Site>>) -> Result<Json<Vec<Latest>>> {
    db.require(WATCH, SITE.at(site))?;
    db.watch(SITE.at(site));
    db.all(
        "SELECT s.id AS sensor_id, s.name, s.unit, l.at, l.value FROM readings.sensors s LEFT JOIN readings.latest l ON l.sensor_id = s.id WHERE s.site_id = $1 ORDER BY s.name, s.id",
        &[&site],
    )
    .await
    .map(Json)
}

#[derive(Deserialize, Schema)]
struct Between {
    from: Timestamp,
    to: Timestamp,
}

#[derive(Serialize, Schema, Record)]
struct Reading {
    at: Timestamp,
    value: f64,
}

async fn history(
    db: Reader,
    Path(id): Path<Id<Sensor>>,
    Query(range): Query<Between>,
) -> Result<Json<Vec<Reading>>> {
    let sensor: Sensor = db
        .one("SELECT * FROM readings.sensors WHERE id = $1", &[&id])
        .await?;
    let _site: Site = db.find(sensor.site_id).await?;
    db.all(
        "SELECT at, value FROM readings.readings WHERE sensor_id = $1 AND at >= $2 AND at < $3 ORDER BY at LIMIT 10000",
        &[&id, &range.from, &range.to],
    )
    .await
    .map(Json)
}

/// What is older than the setting says goes, each site by its own: set for it, or for a site it is within, or for all.
async fn forget_old(due: Due) -> Result<()> {
    due.transaction(|tx| async move {
        let sites: Vec<Site> = tx.find_all(anyone()).await?;
        let mut by_days: std::collections::BTreeMap<i64, Vec<Id<Site>>> = std::collections::BTreeMap::new();
        for site in sites {
            let days = tx.setting(&KEEP_DAYS, Some(SITE.at(site.id))).await?;
            by_days.entry(days).or_default().push(site.id);
        }
        let mut gone = 0;
        for (days, sites) in by_days {
            let before = tx.now() - SignedDuration::from_hours(days * 24);
            gone += tx
                .execute(
                    "DELETE FROM readings.readings WHERE at < $1 AND sensor_id IN (SELECT id FROM readings.sensors WHERE site_id = ANY ($2))",
                    &[&before, &sites],
                )
                .await?;
        }
        tx.note("gone", gone);
        Ok(())
    })
    .await
}
