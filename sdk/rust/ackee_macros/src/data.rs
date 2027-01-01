//! `#[derive(Data)]`, `#[derive(Resource)]` and `#[system]` (ABI 1.52, Phase 26).

use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};
use syn::spanned::Spanned;
use syn::{
    Attribute, DeriveInput, Expr, ExprLit, FnArg, GenericArgument, ItemFn, Lit, Meta, Pat,
    PathArguments, Token, Type, punctuated::Punctuated,
};

use crate::{c_string_literal, named_fields, reflect_field};

fn has_repr_c(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("repr")
            && a.parse_args_with(Punctuated::<syn::Ident, Token![,]>::parse_terminated)
                .is_ok_and(|reprs| reprs.iter().any(|r| r == "C"))
    })
}

/// What `Data` and `Resource` share: every field reflected, `#[repr(C)]`, `Copy`.
fn plain_data(
    input: &DeriveInput,
    what: &str,
) -> syn::Result<(TokenStream2, TokenStream2, TokenStream2)> {
    let name = &input.ident;
    let fields = named_fields(input, what)?;
    if !has_repr_c(&input.attrs) {
        return Err(syn::Error::new_spanned(
            name,
            format!(
                "a {what} is stored as bytes the engine and other languages read, so it needs \
                 `#[repr(C)]`"
            ),
        ));
    }
    let mut reflected = Vec::new();
    for field in &fields {
        let attr = field.attrs.iter().find(|a| a.path().is_ident("property"));
        reflected.push(reflect_field(name, field, attr)?);
    }
    let infos = reflected.iter().map(|f| &f.info);
    let exts = reflected.iter().map(|f| &f.ext);
    let types: Vec<_> = reflected.iter().map(|f| &f.ty).collect();
    let consts = quote! {
        const FIELDS: &'static [::ackee::__private::FieldInfo] = &[#(#infos),*];
        const FIELD_EXTS: &'static [::ackee::__private::FieldExt] = &[#(#exts),*];
    };
    let register = quote! {
        fn register_types(types: &mut ::ackee::__private::TypeRegistry) {
            #(<#types as ::ackee::Property>::register_types(types);)*
        }
    };
    let checks = quote! {
        const _: () = {
            // Plain data is moved by copying its bytes: it must be `Copy`, which keeps out
            // strings, arrays and anything else that owns memory.
            fn must_be_copy<T: ::core::marker::Copy>() {}
            fn check() {
                must_be_copy::<#name>();
            }
        };
    };
    Ok((consts, register, checks))
}

pub(crate) fn expand_data(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let name = &input.ident;
    let (consts, register, checks) = plain_data(input, "data component")?;
    let type_name = c_string_literal(&name.to_string());
    Ok(quote! {
        // SAFETY: `#[repr(C)]` (checked by the derive), described field by field with
        // `offset_of!`.
        unsafe impl ::ackee::Data for #name {
            const NAME: &'static ::core::ffi::CStr = #type_name;
            #consts
            #register
        }
        #checks
    })
}

pub(crate) fn expand_resource(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let name = &input.ident;
    let (consts, register, checks) = plain_data(input, "resource")?;
    let type_name = c_string_literal(&name.to_string());
    let (mut replicated, mut persistent) = (false, false);
    for attr in input.attrs.iter().filter(|a| a.path().is_ident("resource")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("replicated") {
                replicated = true;
                Ok(())
            } else if meta.path.is_ident("persistent") {
                persistent = true;
                Ok(())
            } else {
                Err(meta.error("unknown resource option (expected replicated or persistent)"))
            }
        })?;
    }
    Ok(quote! {
        // SAFETY: as for a data component.
        unsafe impl ::ackee::Resource for #name {
            const NAME: &'static ::core::ffi::CStr = #type_name;
            #consts
            const REPLICATED: bool = #replicated;
            const PERSISTENT: bool = #persistent;
            #register
        }
        #checks
    })
}

/// One parameter of a system function, by what it asks for.
enum Param {
    Ctx,
    /// Boxed: a parsed type is large, and the other variants are small.
    Query {
        data: Box<Type>,
        filter: Option<Box<Type>>,
    },
    Res(Box<Type>, bool),
    Commands,
    Events,
}

/// The last path segment of a type, with its generic arguments.
fn last_segment(ty: &Type) -> Option<&syn::PathSegment> {
    match ty {
        Type::Path(path) if path.qself.is_none() => path.path.segments.last(),
        _ => None,
    }
}

fn type_args(segment: &syn::PathSegment) -> Vec<Type> {
    match &segment.arguments {
        PathArguments::AngleBracketed(args) => args
            .args
            .iter()
            .filter_map(|a| match a {
                GenericArgument::Type(t) => Some(t.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn classify(ty: &Type) -> syn::Result<Param> {
    if let Type::Reference(reference) = ty
        && last_segment(&reference.elem).is_some_and(|s| s.ident == "SystemCtx")
    {
        return Ok(Param::Ctx);
    }
    let Some(segment) = last_segment(ty) else {
        return Err(syn::Error::new_spanned(ty, PARAM_HELP));
    };
    let args = type_args(segment);
    match segment.ident.to_string().as_str() {
        "Query" => match args.as_slice() {
            [data] => Ok(Param::Query {
                data: Box::new(data.clone()),
                filter: None,
            }),
            [data, filter] => Ok(Param::Query {
                data: Box::new(data.clone()),
                filter: Some(Box::new(filter.clone())),
            }),
            _ => Err(syn::Error::new_spanned(
                ty,
                "a query is `Query<Data>` or `Query<Data, Filter>`",
            )),
        },
        "Res" | "ResMut" => match args.as_slice() {
            [resource] => Ok(Param::Res(
                Box::new(resource.clone()),
                segment.ident == "ResMut",
            )),
            _ => Err(syn::Error::new_spanned(
                ty,
                "a resource is `Res<R>` or `ResMut<R>`",
            )),
        },
        "Commands" => Ok(Param::Commands),
        "Events" => Ok(Param::Events),
        _ => Err(syn::Error::new_spanned(ty, PARAM_HELP)),
    }
}

const PARAM_HELP: &str = "a system's parameters are `&SystemCtx`, `Query<Data, Filter>`, `Res<R>`, \
     `ResMut<R>`, `Commands` and, for a system with a trigger, `Events`";

/// The components a query's data writes and reads, by their type's text, for catching two terms
/// that alias one write.
fn accesses(ty: &Type, out: &mut Vec<(String, bool, proc_macro2::Span)>) {
    match ty {
        Type::Tuple(tuple) => {
            for element in &tuple.elems {
                accesses(element, out);
            }
        }
        Type::Paren(paren) => accesses(&paren.elem, out),
        Type::Reference(reference) => {
            let elem = &reference.elem;
            out.push((
                quote!(#elem).to_string().replace(' ', ""),
                reference.mutability.is_some(),
                ty.span(),
            ));
        }
        Type::Path(_) => {
            if let Some(segment) = last_segment(ty)
                && segment.ident == "Marked"
                && let [inner] = type_args(segment).as_slice()
            {
                out.push((quote!(#inner).to_string().replace(' ', ""), true, ty.span()));
            }
        }
        _ => {}
    }
}

/// `#[system(stage = update, before = "label", after = "label", replaces = "label", parallel,
/// main_thread, predicted, on_event = "name", on_added = T, on_changed = T, on_removed = T)]`.
pub(crate) fn expand_system(attr: TokenStream2, item: ItemFn) -> syn::Result<TokenStream2> {
    let name = &item.sig.ident;
    if !item.sig.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &item.sig.generics,
            "a system cannot be generic",
        ));
    }
    if item.sig.asyncness.is_some() || item.sig.unsafety.is_some() {
        return Err(syn::Error::new_spanned(
            &item.sig,
            "a system is a plain `fn`",
        ));
    }
    if !matches!(item.sig.output, syn::ReturnType::Default) {
        return Err(syn::Error::new_spanned(
            &item.sig.output,
            "a system returns nothing",
        ));
    }

    let mut stage = quote!(::ackee::ffi::ACKEE_STAGE_UPDATE);
    let mut flags = Vec::new();
    let mut before = Vec::new();
    let mut after = Vec::new();
    let mut replaces = None;
    let mut trigger = None;
    let options =
        syn::parse::Parser::parse2(Punctuated::<Meta, Token![,]>::parse_terminated, attr)?;
    for option in options {
        let key = option
            .path()
            .get_ident()
            .map(ToString::to_string)
            .unwrap_or_default();
        match (key.as_str(), &option) {
            ("stage", Meta::NameValue(nv)) => {
                let Expr::Path(path) = &nv.value else {
                    return Err(syn::Error::new_spanned(&nv.value, STAGE_HELP));
                };
                let value = path
                    .path
                    .get_ident()
                    .map(ToString::to_string)
                    .unwrap_or_default();
                stage = match value.as_str() {
                    "pre_update" => quote!(::ackee::ffi::ACKEE_STAGE_PRE_UPDATE),
                    "fixed_update" => quote!(::ackee::ffi::ACKEE_STAGE_FIXED_UPDATE),
                    "update" => quote!(::ackee::ffi::ACKEE_STAGE_UPDATE),
                    "post_update" => quote!(::ackee::ffi::ACKEE_STAGE_POST_UPDATE),
                    _ => return Err(syn::Error::new_spanned(&nv.value, STAGE_HELP)),
                };
            }
            ("before" | "after" | "replaces", Meta::NameValue(nv)) => {
                let Expr::Lit(ExprLit {
                    lit: Lit::Str(text),
                    ..
                }) = &nv.value
                else {
                    return Err(syn::Error::new_spanned(&nv.value, "a label is a string"));
                };
                match key.as_str() {
                    "before" => before.push(text.value()),
                    "after" => after.push(text.value()),
                    _ if replaces.is_some() => {
                        return Err(syn::Error::new_spanned(
                            &option,
                            "a system replaces one system at most",
                        ));
                    }
                    _ => replaces = Some(text.value()),
                }
            }
            ("on_event" | "on_added" | "on_changed" | "on_removed", Meta::NameValue(nv)) => {
                if trigger.is_some() {
                    return Err(syn::Error::new_spanned(
                        &option,
                        "a system has one trigger at most",
                    ));
                }
                trigger = Some(trigger_of(&key, &nv.value)?);
            }
            ("parallel", Meta::Path(_)) => flags.push(quote!(::ackee::ffi::ACKEE_SYSTEM_PARALLEL)),
            ("main_thread", Meta::Path(_)) => {
                flags.push(quote!(::ackee::ffi::ACKEE_SYSTEM_MAIN_THREAD))
            }
            ("predicted", Meta::Path(_)) => {
                flags.push(quote!(::ackee::ffi::ACKEE_SYSTEM_PREDICTED))
            }
            _ => {
                return Err(syn::Error::new_spanned(
                    &option,
                    "unknown system option (expected stage = .., before = \"..\", after = \"..\", \
                     replaces = \"..\", on_event = \"..\", on_added = T, on_changed = T, \
                     on_removed = T, parallel, main_thread or predicted)",
                ));
            }
        }
    }

    let mut params = Vec::new();
    for input in &item.sig.inputs {
        let FnArg::Typed(typed) = input else {
            return Err(syn::Error::new_spanned(
                input,
                "a system is a free function",
            ));
        };
        if !matches!(&*typed.pat, Pat::Ident(_)) {
            return Err(syn::Error::new_spanned(&typed.pat, "name each parameter"));
        }
        let param = classify(&typed.ty)?;
        if matches!(param, Param::Events) && trigger.is_none() {
            return Err(syn::Error::new_spanned(
                &typed.ty,
                "`Events` says what fired a system, so the system needs a trigger: on_event, \
                 on_added, on_changed or on_removed",
            ));
        }
        params.push(param);
    }

    // Two terms that alias one write, across all of the system's queries.
    let mut seen = Vec::new();
    for param in &params {
        if let Param::Query { data, .. } = param {
            accesses(data, &mut seen);
        }
    }
    for (i, (ty, write, span)) in seen.iter().enumerate() {
        for (other, other_write, _) in &seen[i + 1..] {
            if ty == other && (*write || *other_write) {
                return Err(syn::Error::new(
                    *span,
                    format!(
                        "`{ty}` is written by one term and reached by another; a system's queries \
                         may not alias a write"
                    ),
                ));
            }
        }
    }
    // A resource named twice, one of them a write.
    let mut resources = Vec::new();
    for param in &params {
        if let Param::Res(ty, write) = param {
            let text = quote!(#ty).to_string().replace(' ', "");
            if let Some((_, other)) = resources.iter().find(|(t, _): &&(String, bool)| *t == text)
                && (*write || *other)
            {
                return Err(syn::Error::new_spanned(
                    ty,
                    "a resource is reached twice, once to write it",
                ));
            }
            resources.push((text, *write));
        }
    }

    let mut decl = Vec::new();
    let mut args = Vec::new();
    // Evaluated at once, so a forbidden term fails the build even if nothing runs the system.
    let mut checks = Vec::new();
    let mut query_index = 0u32;
    let mut resource_index = 0u32;
    let mut commands = false;
    for param in &params {
        match param {
            Param::Ctx => args.push(quote!(ctx)),
            Param::Events => args.push(quote!(::ackee::Events::new(ctx))),
            Param::Query { data, filter } => {
                let filter: Type = filter
                    .as_deref()
                    .cloned()
                    .unwrap_or_else(|| syn::parse_quote!(()));
                decl.push(quote!(.query::<#data, #filter>()));
                checks.push(quote!(
                    const _: () = <#data as ::ackee::QueryData>::CHECK;
                ));
                args.push(quote!(::ackee::Query::<#data, #filter>::new(ctx, #query_index)));
                query_index += 1;
            }
            Param::Res(ty, write) => {
                decl.push(quote!(.resource::<#ty>(#write)));
                let wrapper = if *write { quote!(ResMut) } else { quote!(Res) };
                args.push(quote!(::ackee::#wrapper::<#ty>::new(ctx, #resource_index)));
                resource_index += 1;
            }
            Param::Commands => {
                commands = true;
                args.push(quote!(::ackee::Commands::new(ctx)));
            }
        }
    }
    if commands {
        decl.push(quote!(.commands()));
    }
    let before = before.iter().map(|l| quote!(.before(#l)));
    let after = after.iter().map(|l| quote!(.after(#l)));
    let replaces = replaces.iter().map(|l| quote!(.replaces(#l)));
    let trigger = trigger.iter();
    let flags = if flags.is_empty() {
        quote!(0)
    } else {
        quote!(#(#flags)|*)
    };
    let label = c_string_literal(&name.to_string());
    let run = format_ident!("__ackee_system_run");
    let vis = &item.vis;

    Ok(quote! {
        #item

        #(#checks)*

        /// The declaration of the system of the same name, for `ackee::module!`'s `systems:`.
        #[allow(non_camel_case_types)]
        #[doc(hidden)]
        #vis struct #name {
            _private: (),
        }

        impl #name {
            unsafe extern "C" fn #run(
                raw: *const ::ackee::ffi::AckeeSystemContext,
            ) -> ::ackee::ffi::AckeeStatus {
                // SAFETY: the engine calls `run` with the context of this call.
                unsafe {
                    ::ackee::__private::run_system(raw, #label, |ctx: &::ackee::SystemCtx| {
                        #[allow(unused_variables)]
                        let ctx = ctx;
                        #name(#(#args),*);
                    })
                }
            }
        }

        impl ::ackee::System for #name {
            fn declaration() -> ::ackee::__private::SystemDecl {
                ::ackee::__private::SystemDecl::new(#label, #stage, #flags)
                    #(#before)*
                    #(#after)*
                    #(#replaces)*
                    #(#trigger)*
                    #(#decl)*
                    .run(Self::#run)
            }
        }
    })
}

/// The declaration of a trigger: an event's name, or a component's type (or, for added and
/// removed, a name, which may be a behaviour's).
fn trigger_of(key: &str, value: &Expr) -> syn::Result<TokenStream2> {
    let kind = match key {
        "on_event" => quote!(ACKEE_TRIGGER_ON_EVENT),
        "on_added" => quote!(ACKEE_TRIGGER_ON_ADDED),
        "on_changed" => quote!(ACKEE_TRIGGER_ON_CHANGED),
        _ => quote!(ACKEE_TRIGGER_ON_REMOVED),
    };
    let subject = match value {
        Expr::Lit(ExprLit {
            lit: Lit::Str(text),
            ..
        }) if !text.value().is_empty() => quote!(#text),
        Expr::Path(path) if key != "on_event" => quote!(<#path as ::ackee::Term>::TERM),
        _ if key == "on_event" => {
            return Err(syn::Error::new_spanned(
                value,
                "an event is named by a string, as `on_event = \"physics.CollisionBegin\"`",
            ));
        }
        _ => {
            return Err(syn::Error::new_spanned(
                value,
                "expected a data component's type, or a component's name as a string",
            ));
        }
    };
    Ok(quote!(.trigger(::ackee::ffi::#kind, #subject)))
}

const STAGE_HELP: &str = "expected a stage: pre_update, fixed_update, update or post_update";
