use std::path::PathBuf;

use proc_macro2::TokenStream;
use quote::quote;
use syn::{
    Error, LitStr, Result, Token,
    parse::{Parse, ParseStream},
};

/// The folder, and the name a database knows its files by.
pub struct Of {
    pub folder: LitStr,
    pub name: Option<LitStr>,
}

impl Parse for Of {
    fn parse(input: ParseStream) -> Result<Self> {
        let folder = input.parse()?;
        let name = match input.parse::<Option<Token![,]>>()? {
            Some(_) => Some(input.parse()?),
            None => None,
        };
        Ok(Self { folder, name })
    }
}

pub fn read(folder: &LitStr, name: Option<&LitStr>) -> Result<TokenStream> {
    let wrong = |why: String| Error::new_spanned(folder, why);
    let named = std::env::var("ROKA_EMBEDS").unwrap_or_default();
    if !named.split(':').any(|one| one == folder.value()) {
        return Err(wrong(format!(
            "Cargo would not see a new file in {0}: its build.rs has to say `fn main() {{ roka_build::embeds([\"{0}\"]); }}`, with roka-build in [build-dependencies]",
            folder.value()
        )));
    }
    let root = std::env::var("CARGO_MANIFEST_DIR").map_err(|e| wrong(e.to_string()))?;
    let root = PathBuf::from(root);
    let at = root.join(folder.value());
    let entries = std::fs::read_dir(&at).map_err(|e| wrong(format!("{}: {e}", at.display())))?;
    let mut files: Vec<PathBuf> = entries
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.extension().is_some_and(|e| e == "sql"))
        .collect();
    files.sort();
    if files.is_empty() {
        return Err(wrong(format!("{}: no .sql files", at.display())));
    }
    let mut all = Vec::new();
    for file in &files {
        let (Some(name), Some(path)) = (file.file_name().and_then(|n| n.to_str()), file.to_str())
        else {
            return Err(wrong(format!("{}: not a name in UTF-8", file.display())));
        };
        all.push(quote!(::roka::__private::File { name: #name, sql: include_str!(#path) }));
    }
    let name = name.map_or_else(|| quote!(env!("CARGO_PKG_NAME")), |name| quote!(#name));
    Ok(quote!(::roka::__private::Set { name: #name, files: &[#(#all),*] }))
}
