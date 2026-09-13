//! Procedural macros for the Ackee Rust SDK. Use them through the `ackee` crate.

use proc_macro::TokenStream;
use proc_macro2::{Literal, Span};
use quote::quote;
use syn::{Data, DeriveInput, Fields, parse_macro_input};

mod edition;

/// Implements `ackee::Component` for a struct, reflecting every field marked `#[property]`.
///
/// ```ignore
/// #[derive(Component, Default)]
/// pub struct Spinner {
///     #[property]
///     degrees_per_second: f32,
///     cache: Vec<u8>, // not reflected
/// }
/// ```
#[proc_macro_derive(Component, attributes(property))]
pub fn derive_component(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand_component(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

fn expand_component(input: &DeriveInput) -> syn::Result<proc_macro2::TokenStream> {
    let name = &input.ident;
    if !input.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &input.generics,
            "Ackee components cannot be generic",
        ));
    }
    let Data::Struct(data) = &input.data else {
        return Err(syn::Error::new_spanned(
            name,
            "`#[derive(Component)]` only supports structs",
        ));
    };
    let fields = match &data.fields {
        Fields::Named(named) => named.named.iter().collect::<Vec<_>>(),
        Fields::Unit => Vec::new(),
        Fields::Unnamed(_) => {
            return Err(syn::Error::new_spanned(
                name,
                "component properties need named fields",
            ));
        }
    };

    let mut infos = Vec::new();
    for field in fields {
        if !field.attrs.iter().any(|a| a.path().is_ident("property")) {
            continue;
        }
        let ident = field.ident.as_ref().expect("named field");
        let ty = &field.ty;
        let field_name = c_string_literal(&ident.to_string());
        infos.push(quote! {
            ::ackee::__private::FieldInfo::new(
                #field_name,
                <#ty as ::ackee::Property>::TYPE,
                ::core::mem::offset_of!(#name, #ident),
            )
        });
    }
    let type_name = c_string_literal(&name.to_string());

    Ok(quote! {
        impl ::ackee::Component for #name {
            const NAME: &'static ::core::ffi::CStr = #type_name;
            const FIELDS: &'static [::ackee::__private::FieldInfo] = &[#(#infos),*];
        }
    })
}

fn c_string_literal(value: &str) -> Literal {
    let c_string = std::ffi::CString::new(value).expect("identifiers contain no NUL bytes");
    let mut literal = Literal::c_string(&c_string);
    literal.set_span(Span::call_site());
    literal
}

/// Expands to the calling crate's Rust edition as a `u32`, or to a compile error if it
/// is older than 2024. Used by `ackee::module!`; not meant to be called directly.
#[doc(hidden)]
#[proc_macro]
pub fn __module_edition(_input: TokenStream) -> TokenStream {
    let result = std::env::var("CARGO_MANIFEST_DIR")
        .map_err(|_| "CARGO_MANIFEST_DIR is not set; build the module with Cargo".to_string())
        .and_then(|dir| edition::detect(std::path::Path::new(&dir)));
    match result {
        Ok(edition) if edition >= edition::MINIMUM => {
            let literal = Literal::u32_suffixed(edition);
            quote!(#literal).into()
        }
        Ok(edition) => {
            let message = format!(
                "Ackee gameplay modules require Rust edition {} or newer, but this crate uses edition {edition}. \
                 Set `edition = \"2024\"` in Cargo.toml.",
                edition::MINIMUM
            );
            quote!(::core::compile_error!(#message)).into()
        }
        Err(message) => {
            let message = format!("could not determine the crate's Rust edition: {message}");
            quote!(::core::compile_error!(#message)).into()
        }
    }
}
