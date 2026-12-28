//! The derives of Roka. Use them through the `roka` crate, which says what each is for.

mod choice;
mod elsewhere;
mod migrations;
mod record;
mod schema;
mod single;

use proc_macro::TokenStream;
use syn::{DeriveInput, parse_macro_input};

/// A row of a query, or of a table: `#[derive(Record)]` reads and writes each field by the column of its name, and gives a
/// `Column` for each, such as `Order::store_id`, for rules and lists. A field with `#[record(secret)]` is left out of the audit.
#[proc_macro_derive(Record, attributes(record))]
pub fn record(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    record::derive(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// What something looks like as JSON: it is checked by it when it comes in, and described by it in the OpenAPI description.
///
/// `#[check(length = 1..=80)]` limits a text, `range` a number, `items` a list, `format = "email"` says what a text has to be.
/// The names are those serde gives: `rename`, `rename_all`, `default` and `skip` are read from `#[serde(...)]`.
#[proc_macro_derive(Schema, attributes(check, form, serde, schema))]
pub fn schema(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    schema::derive(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// The fields of what is sent for something, beside `#[derive(Schema)]`: an `Entry` for each, such as `Refund::amount`, for what a form
/// says of it.
#[proc_macro_derive(Fields, attributes(serde))]
pub fn fields(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    schema::entries(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// An enum whose variants hold nothing, kept in a text column and sent as its name in snake case: `#[derive(Choice)]` gives it
/// `Serialize`, `Deserialize`, `Schema`, `Display`, `FromStr` and what a column needs.
#[proc_macro_derive(Choice)]
pub fn choice(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    choice::derive(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// A type of one's own that is kept in one column, as another is that has one already: with `#[single(as = Decimal)]` a field can be of
/// it, `Decimal::from(it)` is what is kept, and `Self::try_from(Decimal)` what is read. `#[single(as = Decimal, ordered)]` where more of
/// one is more of the other: rules may say `at_least`, a filter from where to where. How it looks as JSON it says itself, by
/// `Serialize`, `Deserialize` and `Schema`.
#[proc_macro_derive(Single, attributes(single))]
pub fn single(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    single::derive(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// The `.sql` files of a folder beside `Cargo.toml`, in the order of their names, put into the program when it is built:
/// `migrations!("migrations")`. A database knows them by the name of the package, or by the name given after the folder.
#[proc_macro]
pub fn migrations(input: TokenStream) -> TokenStream {
    let migrations::Of { folder, name } = parse_macro_input!(input as migrations::Of);
    migrations::read(&folder, name.as_ref())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

#[proc_macro_derive(Elsewhere, attributes(elsewhere))]
pub fn elsewhere(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    elsewhere::derive(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}
