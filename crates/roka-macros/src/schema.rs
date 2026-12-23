use proc_macro2::TokenStream;
use quote::quote;
use syn::{
    Attribute, Data, DeriveInput, Error, Expr, ExprRange, Fields, Lit, LitStr, Meta, RangeLimits,
    Result, Token, meta::ParseNestedMeta,
};

pub fn derive(input: &DeriveInput) -> Result<TokenStream> {
    let Data::Struct(data) = &input.data else {
        return Err(Error::new_spanned(
            input,
            "a Schema is a struct; an enum of plain names is a Choice",
        ));
    };
    let Fields::Named(fields) = &data.fields else {
        return Err(Error::new_spanned(input, "a Schema has fields with names"));
    };
    let whole = Serde::of(&input.attrs)?;
    let itself = Itself::of(&input.attrs)?;
    let open = itself.open;
    let (mut properties, mut required) = (Vec::new(), Vec::new());
    for field in &fields.named {
        let said = Serde::of(&field.attrs)?;
        let Some(ident) = &field.ident else { continue };
        if said.skip {
            continue;
        }
        let plain = ident.to_string().trim_start_matches("r#").to_owned();
        let name = said
            .rename
            .or_else(|| renamed(&plain, whole.rename_all.as_deref()?))
            .unwrap_or(plain);
        let (ty, limits) = (&field.ty, limits(&field.attrs)?);
        // Without it serde takes one left out for `null`: a change of the name alone would empty all the rest.
        if !said.default && !whole.default && is_edit(ty) {
            return Err(Error::new_spanned(
                ty,
                "an Edit is written with #[serde(default)]: one left out changes nothing",
            ));
        }
        let doc = documented(&field.attrs);
        let left_out = said
            .left_out
            .then(|| quote!(::roka::__private::never_null(&mut one);));
        properties.push(quote! {
            let mut one = <#ty as ::roka::__private::Schema>::schema();
            #left_out
            #limits
            ::roka::__private::about(&mut one, #doc);
            properties.insert(#name.to_owned(), one);
        });
        if !said.default && !whole.default {
            required.push(quote! {
                if !<#ty as ::roka::__private::Schema>::OPTIONAL {
                    required.push(::roka::__private::Json::from(#name));
                }
            });
        }
    }
    let name = &input.ident;
    let title = itself.name.unwrap_or_else(|| name.to_string());
    let doc = documented(&input.attrs);
    let mut generics = input.generics.clone();
    for param in generics.type_params_mut() {
        param
            .bounds
            .push(syn::parse_quote!(::roka::__private::Schema));
    }
    let (implements, of, bounds) = generics.split_for_impl();
    Ok(quote! {
        #[automatically_derived]
        impl #implements ::roka::__private::Schema for #name #of #bounds {
            fn schema() -> ::roka::__private::Json {
                let mut properties = ::roka::__private::Map::new();
                let mut required = ::std::vec::Vec::<::roka::__private::Json>::new();
                #(#properties)*
                #(#required)*
                let mut all = ::roka::__private::json!({
                    "type": "object", "title": #title, "properties": properties, "required": required, "additionalProperties": #open
                });
                ::roka::__private::describe(&mut all, #doc);
                all
            }
        }
    })
}

/// What `#[schema(…)]` says of the whole.
#[derive(Default)]
struct Itself {
    /// What else is sent is let be, where a standard says so.
    open: bool,
    /// What it is called in the description of the interface, where that is not the name of the type.
    name: Option<String>,
}

impl Itself {
    fn of(attributes: &[Attribute]) -> Result<Self> {
        let mut all = Self::default();
        for attribute in attributes.iter().filter(|a| a.path().is_ident("schema")) {
            attribute.parse_nested_meta(|meta| {
                if meta.path.is_ident("open") {
                    all.open = true;
                } else if meta.path.is_ident("name") {
                    all.name = Some(text(&meta)?);
                } else {
                    return Err(meta.error("a Schema knows two things of itself: open and name"));
                }
                Ok(())
            })?;
        }
        Ok(all)
    }
}

fn is_edit(ty: &syn::Type) -> bool {
    matches!(ty, syn::Type::Path(at) if at.path.segments.last().is_some_and(|last| last.ident == "Edit"))
}

#[derive(Default)]
struct Serde {
    rename: Option<String>,
    rename_all: Option<String>,
    default: bool,
    skip: bool,
    /// It is left out where there is none: it never says `null`.
    left_out: bool,
}

impl Serde {
    fn of(attributes: &[Attribute]) -> Result<Self> {
        let mut all = Self::default();
        for attribute in attributes.iter().filter(|a| a.path().is_ident("serde")) {
            attribute.parse_nested_meta(|meta| {
                let is = |name: &str| meta.path.is_ident(name);
                if is("rename") {
                    all.rename = Some(text(&meta)?);
                } else if is("rename_all") {
                    let rule = text(&meta)?;
                    if renamed("", &rule).is_none() {
                        return Err(meta.error(format!("serde has no rename_all = \"{rule}\"")));
                    }
                    all.rename_all = Some(rule);
                } else if is("default") {
                    all.default = true;
                    if meta.input.peek(Token![=]) {
                        text(&meta)?;
                    }
                } else if is("skip") {
                    all.skip = true;
                } else if is("skip_serializing_if") {
                    text(&meta)?;
                    all.default = true;
                    all.left_out = true;
                } else {
                    return Err(meta.error("a Schema does not know this of serde: rename, rename_all, default, skip and skip_serializing_if it does"));
                }
                Ok(())
            })?;
        }
        Ok(all)
    }
}

fn text(meta: &ParseNestedMeta<'_>) -> Result<String> {
    Ok(meta.value()?.parse::<LitStr>()?.value())
}

/// The name of a field as serde has it by a rule; none where it knows no such rule.
fn renamed(name: &str, rule: &str) -> Option<String> {
    let words = || name.split('_').filter(|w| !w.is_empty());
    let capital = |word: &str| {
        let mut letters = word.chars();
        letters
            .next()
            .map(|first| first.to_uppercase().collect::<String>() + letters.as_str())
            .unwrap_or_default()
    };
    Some(match rule {
        "camelCase" => words()
            .enumerate()
            .map(|(i, w)| if i == 0 { w.to_owned() } else { capital(w) })
            .collect(),
        "PascalCase" => words().map(capital).collect(),
        "kebab-case" => name.replace('_', "-"),
        "lowercase" | "snake_case" => name.to_owned(),
        "UPPERCASE" | "SCREAMING_SNAKE_CASE" => name.to_ascii_uppercase(),
        "SCREAMING-KEBAB-CASE" => name.to_ascii_uppercase().replace('_', "-"),
        _ => return None,
    })
}

/// What `#[check(...)]` adds to the schema of a field.
fn limits(attributes: &[Attribute]) -> Result<TokenStream> {
    let mut all = TokenStream::new();
    for attribute in attributes.iter().filter(|a| a.path().is_ident("check")) {
        attribute.parse_nested_meta(|meta| {
            let keys = if meta.path.is_ident("length") {
                ("minLength", "maxLength")
            } else if meta.path.is_ident("items") {
                ("minItems", "maxItems")
            } else if meta.path.is_ident("range") {
                ("minimum", "maximum")
            } else if meta.path.is_ident("format") {
                let format = text(&meta)?;
                all.extend(quote!(::roka::__private::limit(&mut one, "format", #format.into());));
                return Ok(());
            } else {
                return Err(meta.error("there is length, range, items and format to check"));
            };
            let range: ExprRange = meta.value()?.parse()?;
            if matches!(range.limits, RangeLimits::HalfOpen(_)) && range.end.is_some() {
                return Err(Error::new_spanned(&range, "both ends are in it: write 1..=80"));
            }
            for (key, end) in [(keys.0, &range.start), (keys.1, &range.end)] {
                if let Some(end) = end {
                    all.extend(quote!(::roka::__private::limit(&mut one, #key, ::roka::__private::json!(#end));));
                }
            }
            Ok(())
        })?;
    }
    Ok(all)
}

fn documented(attributes: &[Attribute]) -> String {
    let mut lines = Vec::new();
    for attribute in attributes.iter().filter(|a| a.path().is_ident("doc")) {
        if let Meta::NameValue(said) = &attribute.meta
            && let Expr::Lit(said) = &said.value
            && let Lit::Str(said) = &said.lit
        {
            lines.push(said.value().trim().to_owned());
        }
    }
    lines.join(" ").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_without_its_default_is_not_taken() {
        let takes = |field: TokenStream| {
            derive(&syn::parse_quote!(struct Changed { #field about: roka::Edit<String> })).is_ok()
        };
        assert!(takes(quote!(#[serde(default)])));
        assert!(!takes(TokenStream::new()));
    }
}
