//! A name is one thing in the whole system: two modules that give one name to two things do not start, and are both named.

use roka::prelude::*;
use roka_testing::TestApp;

mod sales {
    use roka::prelude::*;

    pub(super) const VIEW: Permission =
        Permission::new("contacts.view", "See the contacts of customers");

    #[derive(Clone, Debug, Serialize, Schema, Record)]
    pub(super) struct Contact {
        pub id: Id<Contact>,
    }
    impl Resource for Contact {
        const NAME: &'static str = "contact";
        const TABLE: &'static str = "sales.contact";
        fn visible() -> Rule<Self> {
            may(VIEW)
        }
    }
}

mod buying {
    use roka::prelude::*;

    pub(super) const VIEW: Permission =
        Permission::new("contacts.view", "See the contacts of suppliers");

    #[derive(Clone, Debug, Serialize, Schema, Record)]
    pub(super) struct Contact {
        pub id: Id<Contact>,
    }
    impl Resource for Contact {
        const NAME: &'static str = "contact";
        const TABLE: &'static str = "buying.contact";
        fn visible() -> Rule<Self> {
            may(VIEW)
        }
    }
}

const CLERK: Role = Role::new("clerk", "Clerk", &[]);

async fn nothing(_: Reader) -> Result<()> {
    Ok(())
}

async fn start(one: Module, other: Module) {
    TestApp::start(App::new("named", "0.1.0").module(one).module(other), &[]).await;
}

#[tokio::test]
#[should_panic(
    expected = "the resource contact is there twice: all::named::sales::Contact in the module sales, and all::named::buying::Contact in the module buying"
)]
async fn two_resources_of_one_name_do_not_start() {
    start(
        Module::new("sales").resource::<sales::Contact>(),
        Module::new("buying").resource::<buying::Contact>(),
    )
    .await;
}

#[tokio::test]
#[should_panic(expected = "the permission contacts.view is there twice")]
async fn two_permissions_of_one_name_do_not_start() {
    start(
        Module::new("sales").permissions(&[sales::VIEW]),
        // Known by the route it stands at.
        Module::new("buying").routes([get("/api/suppliers", buying::VIEW, nothing)]),
    )
    .await;
}

#[tokio::test]
#[should_panic(
    expected = "the role clerk is there twice: in the module sales and in the module buying"
)]
async fn two_roles_of_one_name_do_not_start() {
    start(
        Module::new("sales").role(CLERK),
        Module::new("buying").role(CLERK),
    )
    .await;
}

#[tokio::test]
#[should_panic(
    expected = "GET /api/contacts: the module sales answers there, and the module buying too"
)]
async fn two_routes_at_one_address_do_not_start() {
    start(
        Module::new("sales").routes([get("/api/contacts", SIGNED_IN, nothing)]),
        Module::new("buying").routes([get("/api/contacts", SIGNED_IN, nothing).named("suppliers")]),
    )
    .await;
}

/// What works in several transactions cannot be known again by the key it comes with: it says that nothing is lost by it.
#[tokio::test]
#[should_panic(expected = "what takes a Visit works in more than one transaction")]
async fn a_change_that_would_not_be_known_again_does_not_start_without_saying_so() {
    async fn sends(_: Visit) -> Result<()> {
        Ok(())
    }
    start(
        Module::new("sales").routes([post("/api/letters", SIGNED_IN, sends)]),
        Module::new("buying"),
    )
    .await;
}

const FEW: Setting<i64> = Setting::new("crates.most", "Most crates", || 1);
const MANY: Setting<i64> = Setting::new("crates.most", "Most crates", || 9);

fn crates() -> Module {
    Module::new("crates")
}
fn daily() -> Module {
    let daily = std::time::Duration::from_hours(24);
    crates().round(Round::every(daily, "crates.count", |_| async { Ok(()) }))
}

#[tokio::test]
#[should_panic(expected = "the round crates.count is there twice")]
async fn two_rounds_of_one_name_do_not_start() {
    start(daily(), daily()).await;
}

#[tokio::test]
#[should_panic(expected = "the setting crates.most is there twice")]
async fn two_settings_of_one_name_do_not_start() {
    start(crates().setting(&FEW), crates().setting(&MANY)).await;
}

#[tokio::test]
#[should_panic(expected = "the kind of place yard is there twice")]
async fn two_kinds_of_place_of_one_name_do_not_start() {
    let place = || crates().place(Place { name: "yard" });
    start(place(), place()).await;
}

const YARD: Place = Place { name: "yard" };
const COUNT: Permission = Permission::new("crates.count", "Count the crates of a yard");

/// A record that lies in a yard while nothing its rules ask can be held in one: no role given there would do anything.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Crate {
    id: Id<Crate>,
    yard_id: Id<Crate>,
}
impl Resource for Crate {
    const NAME: &'static str = "crate";
    const TABLE: &'static str = "named.crate";
    fn places() -> Vec<PlaceColumn<Self>> {
        vec![YARD.in_column(Crate::yard_id)]
    }
    fn visible() -> Rule<Self> {
        may(COUNT)
    }
}

#[tokio::test]
#[should_panic(
    expected = "crate lies in a yard, and none of the permissions its rules ask can be held there"
)]
async fn a_record_in_a_place_where_nothing_is_held_does_not_start() {
    start(
        crates().place(YARD).resource::<Crate>(),
        Module::new("yards"),
    )
    .await;
}

#[tokio::test]
#[should_panic(expected = "crates.count can be held in a yard, which is no kind of place here")]
async fn a_permission_in_a_place_that_is_none_does_not_start() {
    let count = COUNT.in_places(&[YARD]);
    start(crates().permissions(&[count]), Module::new("yards")).await;
}
