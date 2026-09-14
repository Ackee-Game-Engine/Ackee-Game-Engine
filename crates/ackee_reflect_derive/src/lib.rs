//! `#[derive(Reflect)]` for engine-owned types. Use it through `ackee_reflect::Reflect`.

use proc_macro::TokenStream;
use quote::quote;
use syn::punctuated::Punctuated;
use syn::{
    Attribute, Data, DeriveInput, Expr, ExprLit, Fields, Lit, Meta, Token, parse_macro_input,
};

/// Implements `ackee_reflect::Reflect` for a struct with named fields (which must be
/// `Clone`) or an enum of unit variants. See the `ackee_reflect::reflect` module docs for
/// the `#[reflect(...)]` options.
#[proc_macro_derive(Reflect, attributes(reflect))]
pub fn derive_reflect(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

fn doc_text(attrs: &[Attribute]) -> Option<String> {
    let lines: Vec<String> = attrs
        .iter()
        .filter(|a| a.path().is_ident("doc"))
        .filter_map(|a| match &a.meta {
            Meta::NameValue(nv) => match &nv.value {
                Expr::Lit(ExprLit {
                    lit: Lit::Str(s), ..
                }) => Some(s.value().trim().to_owned()),
                _ => None,
            },
            _ => None,
        })
        .filter(|line| !line.is_empty())
        .collect();
    (!lines.is_empty()).then(|| lines.join(" "))
}

#[derive(Default)]
struct FieldOptions {
    skip: bool,
    color: bool,
    asset: bool,
    label: Option<String>,
    range: Option<(Expr, Expr)>,
    step: Option<Expr>,
    read_only: bool,
    hidden: bool,
}

fn field_options(attrs: &[Attribute]) -> syn::Result<FieldOptions> {
    let mut options = FieldOptions::default();
    for attr in attrs.iter().filter(|a| a.path().is_ident("reflect")) {
        let items = attr.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)?;
        for item in items {
            let name = item
                .path()
                .get_ident()
                .map(ToString::to_string)
                .unwrap_or_default();
            match (name.as_str(), &item) {
                ("skip", Meta::Path(_)) => options.skip = true,
                ("color", Meta::Path(_)) => options.color = true,
                ("asset", Meta::Path(_)) => options.asset = true,
                ("read_only", Meta::Path(_)) => options.read_only = true,
                ("hidden", Meta::Path(_)) => options.hidden = true,
                ("label", Meta::NameValue(nv)) => match &nv.value {
                    Expr::Lit(ExprLit {
                        lit: Lit::Str(s), ..
                    }) => options.label = Some(s.value()),
                    other => return Err(syn::Error::new_spanned(other, "expected a string")),
                },
                ("step", Meta::NameValue(nv)) => options.step = Some(nv.value.clone()),
                ("range", Meta::List(list)) => {
                    let args =
                        list.parse_args_with(Punctuated::<Expr, Token![,]>::parse_terminated)?;
                    let [min, max] = <[Expr; 2]>::try_from(args.into_iter().collect::<Vec<_>>())
                        .map_err(|_| syn::Error::new_spanned(list, "expected `range(min, max)`"))?;
                    options.range = Some((min, max));
                }
                _ => {
                    return Err(syn::Error::new_spanned(
                        &item,
                        "unknown reflect option (expected skip, color, asset, label = \"..\", \
                         range(min, max), step = x, read_only or hidden)",
                    ));
                }
            }
        }
    }
    Ok(options)
}

fn expand(input: &DeriveInput) -> syn::Result<proc_macro2::TokenStream> {
    let name = &input.ident;
    let name_text = name.to_string();
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    let root = quote!(::ackee_reflect);
    let support = quote!(#root::reflect::derive_support);

    match &input.data {
        Data::Struct(data) => {
            let Fields::Named(named) = &data.fields else {
                return Err(syn::Error::new_spanned(name, "Reflect needs named fields"));
            };
            let mut descs = Vec::new();
            let mut values = Vec::new();
            let mut applies = Vec::new();
            for field in &named.named {
                let options = field_options(&field.attrs)?;
                if options.skip {
                    continue;
                }
                let ident = field.ident.as_ref().expect("named field");
                let label = ident.to_string();
                let ty = &field.ty;
                let adapter = if options.color {
                    quote!(#root::reflect::adapt::AsColor)
                } else if options.asset {
                    quote!(#root::reflect::adapt::AsAsset)
                } else {
                    quote!(#root::reflect::adapt::Plain)
                };
                let adapted = quote!(<#adapter as #root::reflect::adapt::FieldAdapter<#ty>>);
                let display = match &options.label {
                    Some(l) => quote!(::core::option::Option::Some(#l)),
                    None => quote!(::core::option::Option::None),
                };
                let tooltip = match doc_text(&field.attrs) {
                    Some(t) => quote!(::core::option::Option::Some(#t)),
                    None => quote!(::core::option::Option::None),
                };
                let range = match &options.range {
                    Some((min, max)) => {
                        quote!(::core::option::Option::Some(((#min) as f64, (#max) as f64)))
                    }
                    None => quote!(::core::option::Option::None),
                };
                let step = match &options.step {
                    Some(step) => quote!(::core::option::Option::Some((#step) as f64)),
                    None => quote!(::core::option::Option::None),
                };
                let mut flags = Vec::new();
                if options.read_only {
                    flags.push(quote!(#root::FieldFlags::EDIT_READ_ONLY.0));
                }
                if options.hidden {
                    flags.push(quote!(#root::FieldFlags::HIDDEN.0));
                }
                descs.push(quote! {
                    #support::field(
                        #label,
                        #adapted::type_desc(),
                        #adapted::hint(),
                        #support::meta(#display, #tooltip, #range, #step, 0 #(| #flags)*),
                    )
                });
                values.push(quote! {
                    (::std::string::String::from(#label), #adapted::to_value(&self.#ident))
                });
                applies.push(quote! {
                    if let ::core::option::Option::Some(v) = #support::struct_field(fields, #label) {
                        #adapted::apply(&mut next.#ident, v)?;
                    }
                });
            }
            Ok(quote! {
                impl #impl_generics #root::Reflect for #name #ty_generics #where_clause {
                    fn type_desc() -> #root::TypeDesc {
                        #support::struct_desc(
                            #name_text,
                            ::core::mem::size_of::<Self>(),
                            ::core::mem::align_of::<Self>(),
                            ::std::vec![#(#descs),*],
                        )
                    }

                    fn to_value(&self) -> #root::PropertyValue {
                        #root::PropertyValue::Struct(::std::vec![#(#values),*])
                    }

                    fn apply(&mut self, value: &#root::PropertyValue) -> ::core::result::Result<(), #root::WriteError> {
                        let ty = <Self as #root::Reflect>::type_desc();
                        let #root::PropertyValue::Struct(fields) = value else {
                            return ::core::result::Result::Err(#support::mismatch(&ty, value));
                        };
                        if !value.matches(&ty) {
                            return ::core::result::Result::Err(#support::mismatch(&ty, value));
                        }
                        let mut next = ::core::clone::Clone::clone(self);
                        #(#applies)*
                        *self = next;
                        ::core::result::Result::Ok(())
                    }
                }
            })
        }
        Data::Enum(data) => {
            let mut variants = Vec::new();
            for variant in &data.variants {
                if !matches!(variant.fields, Fields::Unit) {
                    return Err(syn::Error::new_spanned(
                        variant,
                        "Reflect enums need unit variants",
                    ));
                }
                variants.push(&variant.ident);
            }
            let labels: Vec<String> = variants.iter().map(ToString::to_string).collect();
            let indices: Vec<i32> = (0..variants.len() as i32).collect();
            Ok(quote! {
                impl #impl_generics #root::Reflect for #name #ty_generics #where_clause {
                    fn type_desc() -> #root::TypeDesc {
                        #support::enum_desc(#name_text, &[#(#labels),*])
                    }

                    fn to_value(&self) -> #root::PropertyValue {
                        #root::PropertyValue::Enum(match self {
                            #(Self::#variants => #indices,)*
                        })
                    }

                    fn apply(&mut self, value: &#root::PropertyValue) -> ::core::result::Result<(), #root::WriteError> {
                        *self = match value {
                            #(#root::PropertyValue::Enum(#indices) => Self::#variants,)*
                            _ => {
                                return ::core::result::Result::Err(#support::mismatch(
                                    &<Self as #root::Reflect>::type_desc(),
                                    value,
                                ));
                            }
                        };
                        ::core::result::Result::Ok(())
                    }
                }
            })
        }
        Data::Union(_) => Err(syn::Error::new_spanned(
            name,
            "Reflect doesn't support unions",
        )),
    }
}
