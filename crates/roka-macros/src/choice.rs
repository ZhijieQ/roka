use proc_macro2::TokenStream;
use quote::quote;
use syn::{Data, DeriveInput, Error, Fields, Result};

pub fn derive(input: &DeriveInput) -> Result<TokenStream> {
    let Data::Enum(data) = &input.data else {
        return Err(Error::new_spanned(input, "a Choice is an enum"));
    };
    let name = &input.ident;
    let (mut variants, mut words) = (Vec::new(), Vec::new());
    for variant in &data.variants {
        if !matches!(variant.fields, Fields::Unit) {
            return Err(Error::new_spanned(
                variant,
                "a variant of a Choice holds nothing",
            ));
        }
        variants.push(&variant.ident);
        words.push(snake(&variant.ident.to_string()));
    }
    let expected = words.join(", ");
    let private = quote!(::roka::__private);
    Ok(quote! {
        #[automatically_derived]
        impl #name {
            /// As it is kept and sent.
            pub const fn as_str(&self) -> &'static str {
                match self { #(Self::#variants => #words,)* }
            }
        }
        #[automatically_derived]
        impl ::std::fmt::Display for #name {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
        #[automatically_derived]
        impl ::std::str::FromStr for #name {
            type Err = #private::NotOneOf;
            fn from_str(word: &str) -> ::std::result::Result<Self, Self::Err> {
                match word {
                    #(#words => ::std::result::Result::Ok(Self::#variants),)*
                    _ => ::std::result::Result::Err(#private::NotOneOf(#expected)),
                }
            }
        }
        #[automatically_derived]
        impl #private::serde::Serialize for #name {
            fn serialize<S: #private::serde::Serializer>(&self, s: S) -> ::std::result::Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }
        #[automatically_derived]
        impl<'de> #private::serde::Deserialize<'de> for #name {
            fn deserialize<D: #private::serde::Deserializer<'de>>(d: D) -> ::std::result::Result<Self, D::Error> {
                let word = <::std::borrow::Cow<'de, str> as #private::serde::Deserialize>::deserialize(d)?;
                word.parse().map_err(#private::serde::de::Error::custom)
            }
        }
        #[automatically_derived]
        impl #private::Schema for #name {
            fn schema() -> #private::Json {
                #private::json!({"type": "string", "enum": [#(#words),*]})
            }
        }
        #[automatically_derived]
        impl #private::ToSql for #name {
            fn to_sql(&self, ty: &#private::Type, out: &mut #private::BytesMut) -> ::std::result::Result<#private::IsNull, #private::SqlError> {
                <&str as #private::ToSql>::to_sql(&self.as_str(), ty, out)
            }
            fn accepts(ty: &#private::Type) -> bool {
                <&str as #private::ToSql>::accepts(ty)
            }
            fn to_sql_checked(&self, ty: &#private::Type, out: &mut #private::BytesMut) -> ::std::result::Result<#private::IsNull, #private::SqlError> {
                <&str as #private::ToSql>::to_sql_checked(&self.as_str(), ty, out)
            }
        }
        #[automatically_derived]
        impl<'a> #private::FromSql<'a> for #name {
            fn from_sql(ty: &#private::Type, raw: &'a [u8]) -> ::std::result::Result<Self, #private::SqlError> {
                ::std::result::Result::Ok(<&str as #private::FromSql>::from_sql(ty, raw)?.parse::<Self>()?)
            }
            fn accepts(ty: &#private::Type) -> bool {
                <&str as #private::FromSql>::accepts(ty)
            }
        }
        #[automatically_derived]
        impl #private::Single for #name {
            const FEW: bool = true;
            const WORDS: &'static [&'static str] = &[#(#words),*];
            fn parse(raw: &str) -> ::std::option::Option<Self> {
                raw.parse().ok()
            }
            fn word(&self) -> ::std::option::Option<&'static str> {
                ::std::option::Option::Some(self.as_str())
            }
        }
    })
}

/// `InTransit` is `in_transit`.
fn snake(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for (i, letter) in name.chars().enumerate() {
        if letter.is_uppercase() && i > 0 {
            out.push('_');
        }
        out.extend(letter.to_lowercase());
    }
    out
}
