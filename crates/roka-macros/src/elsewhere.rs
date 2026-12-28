use proc_macro2::TokenStream;
use quote::quote;
use syn::{Data, DeriveInput, Error, Fields, LitStr, Result};

struct Said {
    column: Option<LitStr>,
    is_id: bool,
    is_version: bool,
}

pub fn derive(input: &DeriveInput) -> Result<TokenStream> {
    let Data::Struct(data) = &input.data else {
        return Err(Error::new_spanned(input, "an Elsewhere is a struct"));
    };
    let Fields::Named(fields) = &data.fields else {
        return Err(Error::new_spanned(
            input,
            "an Elsewhere has fields with names",
        ));
    };
    if !input.generics.params.is_empty() {
        let said = "an Elsewhere has no generics";
        return Err(Error::new_spanned(&input.generics, said));
    }
    let name = &input.ident;
    let (kind, table) = record(input)?;
    let (mut idents, mut types, mut names, mut columns) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (mut constants, mut id, mut version) = (Vec::new(), None, None);
    for field in &fields.named {
        let Some(ident) = &field.ident else { continue };
        let said = field_says(field)?;
        let named = ident.to_string().trim_start_matches("r#").to_owned();
        let column = said
            .column
            .map_or_else(|| named.clone(), |said| said.value());
        let (ty, vis) = (&field.ty, &field.vis);
        if said.is_id && id.replace((ident, ty, column.clone())).is_some() {
            return Err(Error::new_spanned(ident, "one field is the id"));
        }
        if said.is_version && version.replace(column.clone()).is_some() {
            return Err(Error::new_spanned(ident, "one field is the version"));
        }
        constants.push(quote! {
            #vis const #ident: ::roka::sources::Field<#name, #ty> = ::roka::sources::Field::new(#named, #column);
        });
        idents.push(ident);
        types.push(ty);
        names.push(named);
        columns.push(column);
    }
    let Some((id, id_type, id_column)) = id else {
        let said = "say which field is the id: #[elsewhere(id)]";
        return Err(Error::new_spanned(name, said));
    };
    let version = match version {
        Some(column) => quote!(::std::option::Option::Some(#column)),
        None => quote!(::std::option::Option::None),
    };
    let nth = 0..idents.len();
    Ok(quote! {
        #[automatically_derived]
        impl ::roka::sources::Rowed for #name {
            fn names() -> &'static [&'static str] {
                &[#(#names),*]
            }
            fn read(row: &::roka::sources::Row<'_>) -> ::std::result::Result<Self, ::roka::sources::Unfit> {
                ::std::result::Result::Ok(Self {
                    #(#idents: row.named::<#types>(#nth, #names)?,)*
                })
            }
            fn cells(&self) -> ::std::vec::Vec<::roka::sources::Cell> {
                ::std::vec![#(::roka::sources::InCell::cell(&self.#idents)),*]
            }
        }
        #[automatically_derived]
        impl ::roka::sources::Elsewhere for #name {
            const NAME: &'static str = #kind;
            const TABLE: &'static str = #table;
            const COLUMNS: &'static [(&'static str, &'static str)] = &[#((#names, #columns)),*];
            const ID: &'static str = #id_column;
            const VERSION: ::std::option::Option<&'static str> = #version;
            type Id = #id_type;
            fn id(&self) -> Self::Id {
                ::std::clone::Clone::clone(&self.#id)
            }
        }
        #[automatically_derived]
        #[allow(non_upper_case_globals, dead_code, reason = "a column is called as its field is")]
        impl #name {
            #(#constants)*
        }
    })
}

fn record(input: &DeriveInput) -> Result<(LitStr, LitStr)> {
    let (mut kind, mut table) = (None, None);
    let said = input
        .attrs
        .iter()
        .filter(|a| a.path().is_ident("elsewhere"));
    for attribute in said {
        attribute.parse_nested_meta(|meta| {
            let to = if meta.path.is_ident("kind") {
                &mut kind
            } else if meta.path.is_ident("table") {
                &mut table
            } else {
                return Err(meta.error("only `kind` and `table` can be said of the whole"));
            };
            *to = Some(meta.value()?.parse::<LitStr>()?);
            Ok(())
        })?;
    }
    match (kind, table) {
        (Some(kind), Some(table)) => Ok((kind, table)),
        _ => Err(Error::new_spanned(
            &input.ident,
            "say what it is and where: #[elsewhere(kind = \"goods\", table = \"wms.goods\")]",
        )),
    }
}

fn field_says(field: &syn::Field) -> Result<Said> {
    let mut said = Said {
        column: None,
        is_id: false,
        is_version: false,
    };
    let attributes = field
        .attrs
        .iter()
        .filter(|a| a.path().is_ident("elsewhere"));
    for attribute in attributes {
        attribute.parse_nested_meta(|meta| {
            if meta.path.is_ident("id") {
                said.is_id = true;
            } else if meta.path.is_ident("version") {
                said.is_version = true;
            } else if meta.path.is_ident("column") {
                said.column = Some(meta.value()?.parse::<LitStr>()?);
            } else {
                return Err(
                    meta.error("only `id`, `version` and `column = …` can be said of a field")
                );
            }
            Ok(())
        })?;
    }
    Ok(said)
}
