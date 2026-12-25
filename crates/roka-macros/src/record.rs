use proc_macro2::TokenStream;
use quote::quote;
use syn::{Data, DeriveInput, Error, Fields, Result};

/// What stands for something else in SQL than a column, in PostgreSQL 18 (`pg_get_keywords()`, those that are reserved and those of functions
/// and types).
const WORDS_OF_SQL: &str = "all analyse analyze and any array as asc asymmetric authorization binary both case cast check collate \
    collation column concurrently constraint create cross current_catalog current_date current_role \
    current_schema current_time current_timestamp current_user default deferrable desc distinct do else end \
    except false fetch for foreign freeze from full grant group having ilike in initially inner intersect \
    into is isnull join lateral leading left like limit localtime localtimestamp natural not notnull null \
    offset on only or order outer overlaps placing primary references returning right select session_user \
    similar some symmetric system_user table tablesample then to trailing true union unique user using \
    variadic verbose when where window with";

pub fn derive(input: &DeriveInput) -> Result<TokenStream> {
    let Data::Struct(data) = &input.data else {
        return Err(Error::new_spanned(input, "a Record is a struct"));
    };
    let Fields::Named(fields) = &data.fields else {
        return Err(Error::new_spanned(input, "a Record has fields with names"));
    };
    if !input.generics.params.is_empty() {
        return Err(Error::new_spanned(
            &input.generics,
            "a Record has no generics",
        ));
    }
    let mut whole = written_as_it_is(&input.attrs)?;
    for field in &fields.named {
        whole &= written_as_it_is(&field.attrs)?;
    }
    let name = &input.ident;
    let (mut idents, mut types, mut names, mut constants, mut secrets) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (mut sealed, mut personal, mut empty) = (Vec::new(), Vec::new(), Vec::new());
    let mut points = Vec::new();
    for field in &fields.named {
        let Some(ident) = &field.ident else { continue };
        let column = ident.to_string().trim_start_matches("r#").to_owned();
        if WORDS_OF_SQL.split(' ').any(|word| word == column) {
            let said = format!(
                "`{column}` is a word of SQL, where a column of that name has to be quoted in every statement: call the field and its column by what it says, as `most` or `sort_order`"
            );
            return Err(Error::new_spanned(ident, said));
        }
        let (mut kinds, mut elsewhere) = (quote!(::std::option::Option::None), false);
        for attribute in field.attrs.iter().filter(|a| a.path().is_ident("record")) {
            attribute.parse_nested_meta(|meta| {
                if meta.path.is_ident("secret") {
                    secrets.push(column.clone());
                    Ok(())
                } else if meta.path.is_ident("personal") {
                    personal.push(column.clone());
                    Ok(())
                } else if meta.path.is_ident("types") {
                    let these = meta.value()?.parse::<syn::Expr>()?;
                    kinds = quote!(::std::option::Option::Some(#these));
                    Ok(())
                } else if meta.path.is_ident("elsewhere") {
                    elsewhere = true;
                    Ok(())
                } else {
                    Err(meta.error(
                        "only `secret`, `personal`, and of a file `types = …` and `elsewhere` can be said of a field",
                    ))
                }
            })?;
        }
        let (ty, vis) = (&field.ty, &field.vis);
        // What is kept sealed is known by its type: Sealed or Marked, or an Option of it.
        let said = quote!(#ty).to_string().replace(' ', "");
        // What a personal field becomes when its owner goes: nothing, or empty words.
        if personal.last() == Some(&column) {
            if said.starts_with("Option<") {
                empty.push("NULL".to_owned());
            } else if said == "String" {
                empty.push("''".to_owned());
            } else {
                return Err(syn::Error::new_spanned(
                    ty,
                    "a personal field is an Option or a String: it is emptied when its owner goes",
                ));
            }
        }
        for (kind, marked) in [("Sealed", false), ("Marked", true)] {
            if said.trim_end_matches('>').ends_with(kind) {
                sealed.push(quote!((#column, #marked)));
            }
        }
        if column != "id" {
            points.push(quote! {
                <#ty as ::roka::__private::Field>::points_to().map(|to| ::roka::__private::Pointer {
                    field: #column,
                    to,
                    types: #kinds,
                    elsewhere: #elsewhere,
                    labelled: <#ty as ::roka::__private::Field>::REF,
                })
            });
        }
        let doc = format!("The column `{column}`.");
        constants.push(quote! {
            #[doc = #doc]
            #vis const #ident: ::roka::__private::Column<#name, #ty> = ::roka::__private::Column::new(#column);
        });
        idents.push(ident);
        types.push(ty);
        names.push(column);
    }
    let id = idents.iter().find(|ident| **ident == "id").map(|id| {
        quote! {
            fn id(&self) -> ::std::option::Option<::roka::__private::Uuid> {
                ::roka::__private::Single::uuid(&self.#id)
            }
        }
    });
    Ok(quote! {
        #[automatically_derived]
        impl ::roka::__private::Record for #name {
            const WHOLE: bool = #whole;
            const SECRET: &'static [&'static str] = &[#(#secrets),*];
            const SEALED: &'static [(&'static str, bool)] = &[#(#sealed),*];
            const PERSONAL: &'static [&'static str] = &[#(#personal),*];
            const PERSONAL_EMPTY: &'static [&'static str] = &[#(#empty),*];
            fn fields() -> &'static [(&'static str, usize)] {
                static ALL: ::std::sync::LazyLock<::std::vec::Vec<(&'static str, usize)>> = ::std::sync::LazyLock::new(|| {
                    ::std::vec![#((#names, <#types as ::roka::__private::Field>::SUFFIXES.len())),*]
                });
                &ALL
            }
            fn columns() -> &'static [::std::string::String] {
                static ALL: ::std::sync::LazyLock<::std::vec::Vec<::std::string::String>> = ::std::sync::LazyLock::new(|| {
                    let mut all = ::std::vec::Vec::new();
                    #(<#types as ::roka::__private::Field>::columns(#names, &mut all);)*
                    all
                });
                &ALL
            }
            fn kept() -> ::std::vec::Vec<::roka::__private::Kept> {
                let mut all = ::std::vec::Vec::new();
                #(<#types as ::roka::__private::Field>::kept(#names, &mut all);)*
                all
            }
            fn points() -> &'static [::roka::__private::Pointer] {
                static ALL: ::std::sync::LazyLock<::std::vec::Vec<::roka::__private::Pointer>> = ::std::sync::LazyLock::new(|| {
                    let all: ::std::vec::Vec<::std::option::Option<::roka::__private::Pointer>> = ::std::vec![#(#points),*];
                    all.into_iter().flatten().collect()
                });
                &ALL
            }
            fn read(row: &::roka::__private::Row) -> ::std::result::Result<Self, ::roka::__private::PgError> {
                let mut at = 0;
                ::std::result::Result::Ok(Self {
                    #(#idents: <#types as ::roka::__private::Field>::read(row, #names, &mut at)?,)*
                })
            }
            fn read_whole(row: &::roka::__private::Row) -> ::std::result::Result<Self, ::roka::__private::PgError> {
                let mut at = row.len().saturating_sub(<Self as ::roka::__private::Record>::columns().len());
                ::std::result::Result::Ok(Self {
                    #(#idents: <#types as ::roka::__private::Field>::read(row, ::std::concat!("whole ", #names), &mut at)?,)*
                })
            }
            fn write(&self, into: &mut ::std::vec::Vec<::roka::__private::Param>) {
                #(<#types as ::roka::__private::Field>::write(&self.#idents, into);)*
            }
            fn uuid_in(&self, field: &str) -> ::std::option::Option<::roka::__private::Uuid> {
                match field {
                    #(#names => <#types as ::roka::__private::Field>::uuid(&self.#idents),)*
                    _ => ::std::option::Option::None,
                }
            }
            fn number_in(&mut self, field: &str) -> ::std::option::Option<&mut i64> {
                match field {
                    #(#names => <#types as ::roka::__private::Field>::number(&mut self.#idents),)*
                    _ => ::std::option::Option::None,
                }
            }
            #id
        }
        #[automatically_derived]
        #[allow(non_upper_case_globals, dead_code, reason = "a column is called as its field is")]
        impl #name {
            #(#constants)*
        }
    })
}

/// What serde may be told of a record or a field without its JSON being another.
const TOLD: &[&str] = &["default", "deny_unknown_fields", "bound", "crate"];

/// Whether it is written as JSON as it is. Under another name it may not be at all.
fn written_as_it_is(attrs: &[syn::Attribute]) -> Result<bool> {
    let mut whole = true;
    for attribute in attrs.iter().filter(|a| a.path().is_ident("serde")) {
        attribute.parse_nested_meta(|meta| {
            let renamed = ["rename", "rename_all", "rename_all_fields", "alias", "flatten"];
            if renamed.iter().any(|told| meta.path.is_ident(told)) {
                return Err(meta.error(
                    "a Record's fields keep their names as JSON: the column, the audit and what is sent are named alike",
                ));
            }
            whole &= TOLD.iter().any(|told| meta.path.is_ident(told));
            if meta.input.peek(syn::Token![=]) {
                meta.value()?.parse::<syn::Expr>()?;
            } else if meta.input.peek(syn::token::Paren) {
                let inside;
                syn::parenthesized!(inside in meta.input);
                inside.parse::<TokenStream>()?;
            }
            Ok(())
        })?;
    }
    Ok(whole)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_that_is_not_written_as_it_is_is_told() {
        let whole = |of: TokenStream, field: TokenStream| {
            let made = derive(&syn::parse_quote!(#of struct Order { #field note: Option<String> }));
            Some(made.ok()?.to_string().contains("WHOLE : bool = true"))
        };
        let nothing = TokenStream::new;
        assert_eq!(whole(nothing(), nothing()), Some(true));
        assert_eq!(whole(nothing(), quote!(#[serde(default)])), Some(true));
        assert_eq!(
            whole(nothing(), quote!(#[serde(default = "none")])),
            Some(true)
        );
        for field in [
            quote!(#[serde(skip)]),
            quote!(#[serde(skip_serializing)]),
            quote!(#[serde(default, skip_serializing_if = "Option::is_none")]),
            quote!(#[serde(with = "short")]),
            quote!(#[serde(serialize_with = "short")]),
        ] {
            assert_eq!(whole(nothing(), field.clone()), Some(false), "{field}");
        }
        assert_eq!(
            whole(quote!(#[serde(into = "Short")]), nothing()),
            Some(false)
        );
        for renamed in [
            quote!(#[serde(rename = "remark")]),
            quote!(#[serde(rename(serialize = "remark"))]),
            quote!(#[serde(flatten)]),
        ] {
            assert_eq!(whole(nothing(), renamed.clone()), None, "{renamed}");
        }
        assert_eq!(
            whole(quote!(#[serde(rename_all = "camelCase")]), nothing()),
            None
        );
    }

    #[test]
    fn a_field_called_as_a_word_of_sql_is_told_while_it_is_compiled() {
        let made = |field: syn::Ident| {
            let input = syn::parse_quote! { struct Rule { id: Id<Rule>, #field: i64 } };
            derive(&input).map(|_| ()).map_err(|e| e.to_string())
        };
        for word in ["limit", "order", "end"] {
            let no = made(quote::format_ident!("{word}")).unwrap_err();
            assert!(
                no.starts_with(&format!("`{word}` is a word of SQL")),
                "{no}"
            );
        }
        assert!(made(quote::format_ident!("r#where")).is_err());
        for word in ["limits", "state", "r#type", "value"] {
            assert_eq!(made(quote::format_ident!("{word}")), Ok(()));
        }
    }
}
