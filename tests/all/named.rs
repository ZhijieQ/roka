//! A name is one thing in the whole system: two modules that give one name to two things do not start, and are both named.

use crate::{none_begins, none_begins_with_a_database};
use roka::prelude::*;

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

fn both(one: Module, other: Module) -> App {
    App::new("named", "0.1.0").module(one).module(other)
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
async fn two_of_one_name_do_not_start() {
    let place = || crates().place(Place { name: "yard" });
    none_begins([
        (
            both(
                Module::new("sales").resource::<sales::Contact>(),
                Module::new("buying").resource::<buying::Contact>(),
            ),
            concat!(
                "the resource contact is there twice: ",
                module_path!(),
                "::sales::Contact in the module sales, and ",
                module_path!(),
                "::buying::Contact in the module buying"
            ),
        ),
        (
            both(
                Module::new("sales").permissions(&[sales::VIEW]),
                // Known by the route it stands at.
                Module::new("buying").routes([get("/api/suppliers", buying::VIEW, nothing)]),
            ),
            "the permission contacts.view is there twice",
        ),
        (
            both(
                Module::new("sales").role(CLERK),
                Module::new("buying").role(CLERK),
            ),
            "the role clerk is there twice: in the module sales and in the module buying",
        ),
        (
            both(
                Module::new("sales").routes([get("/api/contacts", SIGNED_IN, nothing)]),
                Module::new("buying")
                    .routes([get("/api/contacts", SIGNED_IN, nothing).named("suppliers")]),
            ),
            "GET /api/contacts: the module sales answers there, and the module buying too",
        ),
        (
            both(daily(), daily()),
            "the round crates.count is there twice",
        ),
        (
            both(crates().setting(&FEW), crates().setting(&MANY)),
            "the setting crates.most is there twice",
        ),
        (
            both(place(), place()),
            "the kind of place yard is there twice",
        ),
    ])
    .await;
}

#[tokio::test]
async fn what_can_be_held_nowhere_or_is_not_known_again_does_not_start() {
    async fn sends(_: Visit) -> Result<()> {
        Ok(())
    }
    let count = COUNT.in_places(&[YARD]);
    none_begins_with_a_database([
        (
            both(
                crates().place(YARD).resource::<Crate>(),
                Module::new("yards"),
            ),
            "crate lies in a yard, and none of the permissions its rules ask can be held there",
        ),
        (
            both(crates().permissions(&[count]), Module::new("yards")),
            "crates.count can be held in a yard, which is no kind of place here",
        ),
        // What works in several transactions cannot be known again by the key it comes with: it says that nothing is lost by it.
        (
            both(
                Module::new("sales").routes([post("/api/letters", SIGNED_IN, sends)]),
                Module::new("buying"),
            ),
            "what takes a Visit works in more than one transaction",
        ),
    ])
    .await;
}
