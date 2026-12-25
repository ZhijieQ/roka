use proc_macro2::TokenStream;
use quote::quote;
use syn::{DeriveInput, Error, Result, Type};

const HOW: &str = "a Single says as what it is kept: `#[single(as = Decimal)]`, with `ordered` behind it (`#[single(as = Decimal, ordered)]`) where one can be more than another as that is";

pub fn derive(input: &DeriveInput) -> Result<TokenStream> {
    let name = &input.ident;
    if !input.generics.params.is_empty() {
        return Err(Error::new_spanned(
            &input.generics,
            "a Single has no generics",
        ));
    }
    let (mut kept, mut ordered) = (None::<Type>, false);
    for attribute in input.attrs.iter().filter(|a| a.path().is_ident("single")) {
        attribute.parse_nested_meta(|meta| {
            if meta.path.is_ident("as") {
                kept = Some(meta.value()?.parse()?);
                Ok(())
            } else if meta.path.is_ident("ordered") {
                ordered = true;
                Ok(())
            } else {
                Err(meta.error(HOW))
            }
        })?;
    }
    let kept = kept.ok_or_else(|| Error::new_spanned(name, HOW))?;
    let private = quote!(::roka::__private);
    let result = quote!(::std::result::Result);
    let (ranged, more) = if ordered {
        (
            quote!(<#kept as #private::Single>::RANGED),
            quote! {
                #[automatically_derived]
                impl #private::Ordered for #name {}
            },
        )
    } else {
        (quote!(false), TokenStream::new())
    };
    Ok(quote! {
        #[automatically_derived]
        impl #private::ToSql for #name {
            fn to_sql(&self, ty: &#private::Type, out: &mut #private::BytesMut) -> #result<#private::IsNull, #private::SqlError> {
                let kept = <#kept as ::std::convert::From<Self>>::from(::std::clone::Clone::clone(self));
                #private::ToSql::to_sql(&kept, ty, out)
            }
            fn accepts(ty: &#private::Type) -> bool {
                <#kept as #private::ToSql>::accepts(ty)
            }
            fn to_sql_checked(&self, ty: &#private::Type, out: &mut #private::BytesMut) -> #result<#private::IsNull, #private::SqlError> {
                let kept = <#kept as ::std::convert::From<Self>>::from(::std::clone::Clone::clone(self));
                #private::ToSql::to_sql_checked(&kept, ty, out)
            }
        }
        #[automatically_derived]
        impl<'a> #private::FromSql<'a> for #name {
            fn from_sql(ty: &#private::Type, raw: &'a [u8]) -> #result<Self, #private::SqlError> {
                let kept = <#kept as #private::FromSql>::from_sql(ty, raw)?;
                <Self as ::std::convert::TryFrom<#kept>>::try_from(kept).map_err(::std::convert::Into::into)
            }
            fn accepts(ty: &#private::Type) -> bool {
                <#kept as #private::FromSql>::accepts(ty)
            }
        }
        #[automatically_derived]
        impl #private::Single for #name {
            const RANGED: bool = #ranged;
            fn parse(raw: &str) -> ::std::option::Option<Self> {
                let kept = <#kept as #private::Single>::parse(raw)?;
                <Self as ::std::convert::TryFrom<#kept>>::try_from(kept).ok()
            }
        }
        #more
    })
}
