//! Procedural macros for the Ackee Rust SDK. Use them through the `ackee` crate.

mod data;

use proc_macro::TokenStream;
use proc_macro2::{Literal, Span, TokenStream as TokenStream2};
use quote::{format_ident, quote};
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{
    Attribute, Data, DeriveInput, Expr, ExprLit, ExprUnary, Fields, FnArg, ImplItem, ItemImpl, Lit,
    Meta, Pat, ReturnType, Token, Type, UnOp, parse_macro_input,
};

mod edition;

/// Implements `ackee::Component` for a struct, reflecting every field marked `#[property]`.
///
/// ```ignore
/// #[derive(Component, Default)]
/// #[event(opened(speed: f32))]
/// pub struct Door {
///     #[property(range(0.0, 10.0), tooltip = "Metres per second")]
///     speed: f32,
///     #[property(replicated, notify = on_state)]
///     state: DoorState,
///     cache: Vec<u8>, // not reflected
/// }
/// ```
#[proc_macro_derive(Component, attributes(property, event, component, require))]
pub fn derive_component(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand_component(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Derives `ackee::Data` for a `#[repr(C)]`, `Copy` struct with named fields: a data component
/// stored in the engine's columns (ABI 1.52). Every field is reflected; `#[property(...)]` on a
/// field gives it a behaviour property's options.
#[proc_macro_derive(Data, attributes(property))]
pub fn derive_data(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    data::expand_data(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Derives `ackee::Resource` for a `#[repr(C)]`, `Copy` struct with named fields: a module resource
/// (ABI 1.52). `#[resource(replicated)]` sends its whole value to clients.
#[proc_macro_derive(Resource, attributes(property, resource))]
pub fn derive_resource(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    data::expand_resource(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Makes a function a system (ABI 1.52): its parameters (`&SystemCtx`, `Query<Data, Filter>`,
/// `Res<R>`, `ResMut<R>`, `Commands`) are its declaration, so what it reaches cannot drift from
/// what it says. Options: `stage = pre_update | fixed_update | update | post_update`,
/// `before = "label"`, `after = "label"`, `replaces = "label"` (an engine system it runs in
/// place of, ABI 1.56), `parallel`, `main_thread`, `predicted`, and one trigger (ABI 1.58):
/// `on_event = "name"`, `on_added = T`, `on_changed = T` or `on_removed = T`. A system with a
/// trigger runs only when it fired, and an `Events` parameter says what fired it.
#[proc_macro_attribute]
pub fn system(attr: TokenStream, item: TokenStream) -> TokenStream {
    let item = parse_macro_input!(item as syn::ItemFn);
    data::expand_system(attr.into(), item)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Makes a function one that rules declared in data call by name (ABI 1.59, ADR 0159): it takes
/// `&mut Context` first (or not at all), then the rule's `params`, of any type a component's
/// function takes but an entity. `ctx.entity()` is the entity the rule is for, and `ctx.events()`
/// what fired it. List it in `ackee::module!`'s `functions:`.
#[proc_macro_attribute]
pub fn rule_function(attr: TokenStream, item: TokenStream) -> TokenStream {
    if !attr.is_empty() {
        return syn::Error::new(Span::call_site(), "`#[rule_function]` takes no arguments")
            .into_compile_error()
            .into();
    }
    let item = parse_macro_input!(item as syn::ItemFn);
    expand_rule_function(&item)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Makes a `#[repr(i32)]` enum of unit variants usable as a property, array element,
/// function parameter or result.
#[proc_macro_derive(Enum)]
pub fn derive_enum(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand_enum(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Makes a struct usable as a property or array element. Every field is reflected (and
/// may carry `#[property(...)]` metadata), so every field must be a property type.
#[proc_macro_derive(Struct, attributes(property))]
pub fn derive_struct(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand_struct(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Exposes methods marked `#[function]` to the engine, other modules (in either language)
/// and visual scripts.
///
/// ```ignore
/// #[ackee::functions]
/// impl Door {
///     #[function(graph)]
///     fn open(&mut self, ctx: &mut Context<'_>, speed: f32) -> bool { ... }
/// }
/// ```
/// Makes a component a test (ABI 1.30, Phase 44d): `ackee test` loads `scene` headless, spawns
/// an entity with the component, and plays at most `frames` frames (replaying `replay`, an input
/// recording, if given) while the component checks the world and reports with
/// `ctx.test_fail(..)` or `ctx.test_pass()`. The test is named after the component in snake
/// case unless `name` says otherwise. List the component in `ackee::module!` as any other.
///
/// ```ignore
/// #[ackee::test(scene = "level.ron", frames = 600, replay = "replays/door.ron")]
/// #[derive(Component, Default)]
/// struct OpensTheDoor { ... }
/// ```
#[proc_macro_attribute]
pub fn test(attr: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(
        attr with syn::punctuated::Punctuated::<syn::MetaNameValue, syn::Token![,]>::parse_terminated
    );
    let item = parse_macro_input!(item as syn::ItemStruct);
    expand_test(&args, &item)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

fn expand_test(
    args: &syn::punctuated::Punctuated<syn::MetaNameValue, syn::Token![,]>,
    item: &syn::ItemStruct,
) -> syn::Result<proc_macro2::TokenStream> {
    let (mut scene, mut replay, mut frames, mut name) = (None, None, None, None);
    for arg in args {
        let key = arg
            .path
            .get_ident()
            .map(ToString::to_string)
            .unwrap_or_default();
        let syn::Expr::Lit(syn::ExprLit { lit, .. }) = &arg.value else {
            return Err(syn::Error::new_spanned(&arg.value, "expected a literal"));
        };
        match (key.as_str(), lit) {
            ("scene", syn::Lit::Str(s)) => scene = Some(s.value()),
            ("replay", syn::Lit::Str(s)) => replay = Some(s.value()),
            ("name", syn::Lit::Str(s)) => name = Some(s.value()),
            ("frames", syn::Lit::Int(i)) => frames = Some(i.base10_parse::<u32>()?),
            _ => {
                return Err(syn::Error::new_spanned(
                    arg,
                    "expected `scene = \"..\"`, `frames = N`, `replay = \"..\"` or `name = \"..\"`",
                ));
            }
        }
    }
    let ident = &item.ident;
    let scene =
        scene.ok_or_else(|| syn::Error::new_spanned(ident, "a test needs `scene = \"..\"`"))?;
    let frames =
        frames.ok_or_else(|| syn::Error::new_spanned(ident, "a test needs `frames = N`"))?;
    if frames == 0 {
        return Err(syn::Error::new_spanned(
            ident,
            "a test runs at least one frame",
        ));
    }
    let name = name.unwrap_or_else(|| snake_case(&ident.to_string()));
    let with_nul = |text: &str| format!("{text}\0");
    let (name, component, scene) = (
        with_nul(&name),
        with_nul(&ident.to_string()),
        with_nul(&scene),
    );
    let replay = match replay {
        Some(replay) => {
            let replay = with_nul(&replay);
            quote!(::core::option::Option::Some(#replay))
        }
        None => quote!(::core::option::Option::None),
    };
    let (impl_generics, type_generics, where_clause) = item.generics.split_for_impl();
    Ok(quote! {
        #item

        impl #impl_generics #ident #type_generics #where_clause {
            #[doc(hidden)]
            pub fn __ackee_test() -> ::core::option::Option<::ackee::__private::TestDecl> {
                ::core::option::Option::Some(::ackee::__private::TestDecl {
                    name: #name,
                    component: #component,
                    scene: #scene,
                    replay: #replay,
                    frames: #frames,
                })
            }
        }
    })
}

/// `OpensTheDoor` -> `opens_the_door`.
fn snake_case(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

#[proc_macro_attribute]
pub fn functions(attr: TokenStream, item: TokenStream) -> TokenStream {
    if !attr.is_empty() {
        return syn::Error::new(
            Span::call_site(),
            "`#[ackee::functions]` takes no arguments",
        )
        .into_compile_error()
        .into();
    }
    let item = parse_macro_input!(item as ItemImpl);
    expand_functions(item)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

fn c_string_literal(value: &str) -> Literal {
    let c_string = std::ffi::CString::new(value).expect("identifiers contain no NUL bytes");
    let mut literal = Literal::c_string(&c_string);
    literal.set_span(Span::call_site());
    literal
}

fn named_fields(input: &DeriveInput, what: &str) -> syn::Result<Vec<syn::Field>> {
    if !input.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &input.generics,
            format!("Ackee {what}s cannot be generic"),
        ));
    }
    let Data::Struct(data) = &input.data else {
        return Err(syn::Error::new_spanned(
            &input.ident,
            format!("`#[derive({what})]` only supports structs"),
        ));
    };
    match &data.fields {
        Fields::Named(named) => Ok(named.named.iter().cloned().collect()),
        Fields::Unit => Ok(Vec::new()),
        Fields::Unnamed(_) => Err(syn::Error::new_spanned(
            &input.ident,
            "reflected fields need names",
        )),
    }
}

// ----- Property metadata -------------------------------------------------------------------

/// `#[property(...)]` arguments, turned into a `FieldExt` builder chain.
fn property_ext(ty: &Type, attr: Option<&Attribute>) -> syn::Result<TokenStream2> {
    let ty = static_lifetimes(ty);
    let mut chain = quote!(::ackee::__private::FieldExt::of::<#ty>());
    let Some(attr) = attr else {
        return Ok(chain);
    };
    if matches!(attr.meta, Meta::Path(_)) {
        return Ok(chain);
    }
    let items = attr.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)?;
    for item in items {
        let name = item
            .path()
            .get_ident()
            .map(ToString::to_string)
            .unwrap_or_default();
        let flag = |constant: &str| {
            let constant = format_ident!("{constant}");
            quote!(.with_flags(::ackee::ffi::#constant))
        };
        chain.extend(match (name.as_str(), &item) {
            ("replicated", Meta::Path(_)) => flag("ACKEE_FIELD_REPLICATED"),
            ("save_game", Meta::Path(_)) => flag("ACKEE_FIELD_SAVE_GAME"),
            ("transient", Meta::Path(_)) => flag("ACKEE_FIELD_TRANSIENT"),
            ("read_only", Meta::Path(_)) => flag("ACKEE_FIELD_EDIT_READ_ONLY"),
            ("hidden", Meta::Path(_)) => flag("ACKEE_FIELD_HIDDEN"),
            // With `replicated` (ABI 1.51): which clients the field goes to.
            ("skip_owner", Meta::Path(_)) => flag("ACKEE_FIELD_REP_SKIP_OWNER"),
            ("owner_only", Meta::Path(_)) => flag("ACKEE_FIELD_REP_OWNER_ONLY"),
            ("initial_only", Meta::Path(_)) => flag("ACKEE_FIELD_REP_INITIAL_ONLY"),
            ("notify", Meta::NameValue(nv)) => {
                let function = match &nv.value {
                    Expr::Path(p) if p.path.get_ident().is_some() => {
                        p.path.get_ident().expect("checked").to_string()
                    }
                    Expr::Lit(ExprLit {
                        lit: Lit::Str(s), ..
                    }) => s.value(),
                    other => {
                        return Err(syn::Error::new_spanned(
                            other,
                            "`notify` names a function: `notify = on_health`",
                        ));
                    }
                };
                let function = c_string_literal(&function);
                quote!(.with_flags(::ackee::ffi::ACKEE_FIELD_REP_NOTIFY).with_notify(#function))
            }
            ("tooltip" | "category", Meta::NameValue(nv)) => {
                let Expr::Lit(ExprLit {
                    lit: Lit::Str(text),
                    ..
                }) = &nv.value
                else {
                    return Err(syn::Error::new_spanned(&nv.value, "expected a string"));
                };
                let text = c_string_literal(&text.value());
                let method = format_ident!("with_{name}");
                quote!(.#method(#text))
            }
            ("step", Meta::NameValue(nv)) => {
                let value = &nv.value;
                quote!(.with_step((#value) as f64))
            }
            ("range", Meta::List(list)) => {
                let args = list.parse_args_with(Punctuated::<Expr, Token![,]>::parse_terminated)?;
                let [min, max] = <[Expr; 2]>::try_from(args.into_iter().collect::<Vec<_>>())
                    .map_err(|_| syn::Error::new_spanned(list, "expected `range(min, max)`"))?;
                quote!(.with_range((#min) as f64, (#max) as f64))
            }
            ("quantize", Meta::List(list)) => {
                let args = list.parse_args_with(Punctuated::<Expr, Token![,]>::parse_terminated)?;
                let [min, max, bits] = <[Expr; 3]>::try_from(args.into_iter().collect::<Vec<_>>())
                    .map_err(|_| {
                        syn::Error::new_spanned(list, "expected `quantize(min, max, bits)`")
                    })?;
                quote!(.with_quantization((#min) as f64, (#max) as f64, (#bits) as u32))
            }
            _ => {
                return Err(syn::Error::new_spanned(
                    &item,
                    "unknown property option (expected replicated, skip_owner, owner_only, \
                     initial_only, notify = f, save_game, transient, read_only, hidden, \
                     range(min, max), step = x, tooltip = \"..\", category = \"..\" or \
                     quantize(min, max, bits))",
                ));
            }
        });
    }
    Ok(chain)
}

/// Replaces reference lifetimes with `'static`, so types like `&str` can be named in
/// `const` items.
fn static_lifetimes(ty: &Type) -> Type {
    match ty {
        Type::Reference(reference) => {
            let mut reference = reference.clone();
            reference.lifetime = Some(syn::Lifetime::new("'static", Span::call_site()));
            reference.elem = Box::new(static_lifetimes(&reference.elem));
            Type::Reference(reference)
        }
        other => other.clone(),
    }
}

struct ReflectedField {
    ident: syn::Ident,
    ty: Type,
    info: TokenStream2,
    ext: TokenStream2,
}

fn reflect_field(
    owner: &syn::Ident,
    field: &syn::Field,
    attr: Option<&Attribute>,
) -> syn::Result<ReflectedField> {
    let ident = field.ident.clone().expect("named field");
    let ty = field.ty.clone();
    let field_name = c_string_literal(&ident.to_string());
    let info = quote! {
        ::ackee::__private::FieldInfo::new(
            #field_name,
            <#ty as ::ackee::Property>::TYPE,
            ::core::mem::offset_of!(#owner, #ident),
        )
    };
    let ext = property_ext(&ty, attr)?;
    Ok(ReflectedField {
        ident,
        ty,
        info,
        ext,
    })
}

// ----- Components --------------------------------------------------------------------------

struct EventDecl {
    name: syn::Ident,
    params: Punctuated<EventParam, Token![,]>,
}

struct EventParam {
    name: syn::Ident,
    ty: Type,
}

impl Parse for EventDecl {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let name = input.parse()?;
        let content;
        syn::parenthesized!(content in input);
        let params = content.parse_terminated(
            |p| {
                let name = p.parse()?;
                p.parse::<Token![:]>()?;
                Ok(EventParam {
                    name,
                    ty: p.parse()?,
                })
            },
            Token![,],
        )?;
        Ok(Self { name, params })
    }
}

fn expand_component(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let name = &input.ident;
    let fields = named_fields(input, "Component")?;

    let mut reflected = Vec::new();
    for field in &fields {
        if let Some(attr) = field.attrs.iter().find(|a| a.path().is_ident("property")) {
            reflected.push(reflect_field(name, field, Some(attr))?);
        }
    }
    let infos = reflected.iter().map(|f| &f.info);
    let exts = reflected.iter().map(|f| &f.ext);
    let field_types = reflected.iter().map(|f| &f.ty);

    let mut events = Vec::new();
    let mut event_types = Vec::new();
    for attr in input.attrs.iter().filter(|a| a.path().is_ident("event")) {
        let declarations =
            attr.parse_args_with(Punctuated::<EventDecl, Token![,]>::parse_terminated)?;
        for decl in declarations {
            let event_name = c_string_literal(&decl.name.to_string());
            let params = decl.params.iter().map(|p| {
                let param_name = c_string_literal(&p.name.to_string());
                let ty = static_lifetimes(&p.ty);
                event_types.push(ty.clone());
                quote!(::ackee::__private::ParamEntry::new::<#ty>(#param_name))
            });
            let params: Vec<_> = params.collect();
            events.push(quote! {
                ::ackee::__private::EventEntry::new(#event_name, &[#(#params),*])
            });
        }
    }
    let type_name = c_string_literal(&name.to_string());

    // `#[component(parallel)]` on the type: the engine may tick its entities side by side.
    let mut parallel = false;
    for attr in &input.attrs {
        if !attr.path().is_ident("component") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("parallel") {
                parallel = true;
                Ok(())
            } else {
                Err(meta.error("unknown component option (expected parallel)"))
            }
        })?;
    }

    // `#[require(Other, "Transform")]` on the type (ABI 1.49): the components it requires, a
    // type by its name (its last path segment) or any component by a string.
    let mut requires = Vec::new();
    for attr in input.attrs.iter().filter(|a| a.path().is_ident("require")) {
        let names = attr.parse_args_with(Punctuated::<Expr, Token![,]>::parse_terminated)?;
        for name in names {
            let text = match &name {
                Expr::Lit(ExprLit {
                    lit: Lit::Str(text),
                    ..
                }) => text.value(),
                Expr::Path(path) => match path.path.segments.last() {
                    Some(segment) => segment.ident.to_string(),
                    None => return Err(syn::Error::new_spanned(&name, "expected a type's name")),
                },
                _ => {
                    return Err(syn::Error::new_spanned(
                        &name,
                        "expected a component type or a component's name as a string",
                    ));
                }
            };
            if text.is_empty() {
                return Err(syn::Error::new_spanned(
                    &name,
                    "a required component needs a name",
                ));
            }
            requires.push(text);
        }
    }

    Ok(quote! {
        impl ::ackee::Component for #name {
            const NAME: &'static ::core::ffi::CStr = #type_name;
            const FIELDS: &'static [::ackee::__private::FieldInfo] = &[#(#infos),*];
            const FIELD_EXTS: &'static [::ackee::__private::FieldExt] = &[#(#exts),*];
            const EVENTS: &'static [::ackee::__private::EventEntry] = &[#(#events),*];
            const PARALLEL: bool = #parallel;
            const REQUIRES: &'static [&'static str] = &[#(#requires),*];
            fn register_types(types: &mut ::ackee::__private::TypeRegistry) {
                #(<#field_types as ::ackee::Property>::register_types(types);)*
                #(<#event_types as ::ackee::FunctionArg<'static>>::register_types(types);)*
            }
        }
    })
}

// ----- Enums -------------------------------------------------------------------------------

fn discriminant(expr: &Expr) -> Option<i64> {
    match expr {
        Expr::Lit(ExprLit {
            lit: Lit::Int(int), ..
        }) => int.base10_parse().ok(),
        Expr::Unary(ExprUnary {
            op: UnOp::Neg(_),
            expr,
            ..
        }) => discriminant(expr).map(|v| -v),
        Expr::Group(group) => discriminant(&group.expr),
        Expr::Paren(paren) => discriminant(&paren.expr),
        _ => None,
    }
}

fn expand_enum(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let name = &input.ident;
    let Data::Enum(data) = &input.data else {
        return Err(syn::Error::new_spanned(
            name,
            "`#[derive(Enum)]` only supports enums",
        ));
    };
    if !input.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &input.generics,
            "Ackee enums cannot be generic",
        ));
    }
    let repr_i32 = input.attrs.iter().any(|a| {
        a.path().is_ident("repr")
            && a.parse_args::<syn::Ident>()
                .is_ok_and(|ident| ident == "i32")
    });
    if !repr_i32 {
        return Err(syn::Error::new_spanned(
            name,
            "Ackee enums need `#[repr(i32)]` (the engine stores them as i32)",
        ));
    }
    let mut next: i64 = 0;
    let mut variants = Vec::new();
    for variant in &data.variants {
        if !matches!(variant.fields, Fields::Unit) {
            return Err(syn::Error::new_spanned(
                variant,
                "Ackee enum variants can't have fields",
            ));
        }
        let value = match &variant.discriminant {
            Some((_, expr)) => discriminant(expr).ok_or_else(|| {
                syn::Error::new_spanned(expr, "use an integer literal discriminant")
            })?,
            None => next,
        };
        let value = i32::try_from(value)
            .map_err(|_| syn::Error::new(variant.span(), "discriminant doesn't fit in i32"))?;
        next = i64::from(value) + 1;
        variants.push((variant.ident.clone(), value));
    }
    if variants.is_empty() {
        return Err(syn::Error::new_spanned(
            name,
            "Ackee enums need at least one variant",
        ));
    }
    let type_name = c_string_literal(&name.to_string());
    let value_entries = variants.iter().map(|(ident, value)| {
        let label = c_string_literal(&ident.to_string());
        quote!(::ackee::__private::EnumValue::new(#label, #value))
    });
    let from_arms = variants
        .iter()
        .map(|(ident, value)| quote!(#value => ::core::option::Option::Some(Self::#ident)));
    let to_arms = variants
        .iter()
        .map(|(ident, value)| quote!(Self::#ident => #value));
    // The engine creates array elements as zero bytes, which must be a valid variant.
    let array_element = variants.iter().any(|(_, v)| *v == 0).then(|| {
        quote! {
            // SAFETY: 0 is one of the enum's discriminants.
            unsafe impl ::ackee::ArrayElement for #name {}
        }
    });

    Ok(quote! {
        // SAFETY: `#[repr(i32)]` (checked by the derive) matches ACKEE_PROPERTY_ENUM.
        unsafe impl ::ackee::Property for #name {
            const TYPE: u32 = ::ackee::ffi::ACKEE_PROPERTY_ENUM;
            const TYPE_NAME: ::core::option::Option<&'static ::core::ffi::CStr> =
                ::core::option::Option::Some(#type_name);
            fn register_types(types: &mut ::ackee::__private::TypeRegistry) {
                const VALUES: &[::ackee::__private::EnumValue] = &[#(#value_entries),*];
                types.add_enum(#type_name, VALUES);
            }
        }
        #array_element
        impl ::ackee::FunctionArg<'_> for #name {
            const TYPE: u32 = ::ackee::ffi::ACKEE_PROPERTY_ENUM;
            const TYPE_NAME: ::core::option::Option<&'static ::core::ffi::CStr> =
                ::core::option::Option::Some(#type_name);
            fn from_value(value: ::ackee::Value<'_>) -> ::core::option::Option<Self> {
                match value {
                    ::ackee::Value::Enum(v) => match v {
                        #(#from_arms,)*
                        _ => ::core::option::Option::None,
                    },
                    _ => ::core::option::Option::None,
                }
            }
            fn register_types(types: &mut ::ackee::__private::TypeRegistry) {
                <Self as ::ackee::Property>::register_types(types);
            }
        }
        impl ::ackee::FunctionReturn for #name {
            const TYPE: u32 = ::ackee::ffi::ACKEE_PROPERTY_ENUM;
            const TYPE_NAME: ::core::option::Option<&'static ::core::ffi::CStr> =
                ::core::option::Option::Some(#type_name);
            fn to_value(&self) -> ::core::option::Option<::ackee::Value<'static>> {
                ::core::option::Option::Some(::ackee::Value::Enum(match self {
                    #(#to_arms,)*
                }))
            }
            fn register_types(types: &mut ::ackee::__private::TypeRegistry) {
                <Self as ::ackee::Property>::register_types(types);
            }
        }
    })
}

// ----- Structs -----------------------------------------------------------------------------

fn expand_struct(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let name = &input.ident;
    let fields = named_fields(input, "Struct")?;
    let mut reflected = Vec::new();
    for field in &fields {
        let attr = field.attrs.iter().find(|a| a.path().is_ident("property"));
        reflected.push(reflect_field(name, field, attr)?);
    }
    let infos = reflected.iter().map(|f| &f.info);
    let exts = reflected.iter().map(|f| &f.ext);
    let types: Vec<_> = reflected.iter().map(|f| &f.ty).collect();
    let idents = reflected.iter().map(|f| &f.ident);
    let type_name = c_string_literal(&name.to_string());

    Ok(quote! {
        // SAFETY: the layout is described field by field with `offset_of!`.
        unsafe impl ::ackee::Property for #name {
            const TYPE: u32 = ::ackee::ffi::ACKEE_PROPERTY_STRUCT;
            const TYPE_NAME: ::core::option::Option<&'static ::core::ffi::CStr> =
                ::core::option::Option::Some(#type_name);
            fn register_types(types: &mut ::ackee::__private::TypeRegistry) {
                const FIELDS: &[::ackee::__private::FieldInfo] = &[#(#infos),*];
                const FIELD_EXTS: &[::ackee::__private::FieldExt] = &[#(#exts),*];
                if types.add_struct(
                    #type_name,
                    ::core::mem::size_of::<#name>(),
                    ::core::mem::align_of::<#name>(),
                    FIELDS,
                    FIELD_EXTS,
                ) {
                    #(<#types as ::ackee::Property>::register_types(types);)*
                }
            }
        }
        // SAFETY: every field is an `ArrayElement` (checked below), so zero bytes are valid.
        unsafe impl ::ackee::ArrayElement for #name {}
        const _: () = {
            fn every_field_is_an_array_element(value: &#name) {
                fn check<T: ::ackee::ArrayElement>(_: &T) {}
                #(check(&value.#idents);)*
            }
        };
    })
}

// ----- Functions ---------------------------------------------------------------------------

/// A function's flags, and whether it is an RPC. Options are `pure`, `graph`, `reliable`,
/// and the RPC kind either bare (`server`, `client`, `multicast`) or as `rpc = server`.
fn function_flags(attr: &Attribute) -> syn::Result<(TokenStream2, bool)> {
    if matches!(attr.meta, Meta::Path(_)) {
        return Ok((quote!(0), false));
    }
    let items = attr.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)?;
    let mut flags = Vec::new();
    let mut rpc = false;
    for item in items {
        let (word, spanned): (String, &dyn quote::ToTokens) = match &item {
            Meta::Path(path) if path.get_ident().is_some() => {
                (path.get_ident().unwrap().to_string(), path)
            }
            Meta::NameValue(nv) if nv.path.is_ident("rpc") => match &nv.value {
                syn::Expr::Path(value) if value.path.get_ident().is_some() => {
                    let kind = value.path.get_ident().unwrap().to_string();
                    if !matches!(kind.as_str(), "server" | "client" | "multicast") {
                        return Err(syn::Error::new_spanned(
                            value,
                            "`rpc` is `server`, `client` or `multicast`",
                        ));
                    }
                    (kind, value)
                }
                other => {
                    return Err(syn::Error::new_spanned(
                        other,
                        "`rpc` is `server`, `client` or `multicast`",
                    ));
                }
            },
            other => {
                return Err(syn::Error::new_spanned(
                    other,
                    "unknown function option (expected pure, graph, server, client, multicast, rpc = ... or reliable)",
                ));
            }
        };
        let constant = match word.as_str() {
            "pure" => "ACKEE_FUNCTION_PURE",
            "graph" => "ACKEE_FUNCTION_GRAPH_CALLABLE",
            "server" => "ACKEE_FUNCTION_RPC_SERVER",
            "client" => "ACKEE_FUNCTION_RPC_CLIENT",
            "multicast" => "ACKEE_FUNCTION_RPC_MULTICAST",
            "reliable" => "ACKEE_FUNCTION_RELIABLE",
            _ => {
                return Err(syn::Error::new_spanned(
                    spanned,
                    "unknown function option (expected pure, graph, server, client, multicast, rpc = ... or reliable)",
                ));
            }
        };
        rpc |= matches!(word.as_str(), "server" | "client" | "multicast");
        let constant = format_ident!("{constant}");
        flags.push(quote!(::ackee::ffi::#constant));
    }
    Ok((quote!(0 #(| #flags)*), rpc))
}

fn is_context(ty: &Type) -> bool {
    let Type::Reference(reference) = ty else {
        return false;
    };
    let Type::Path(path) = &*reference.elem else {
        return false;
    };
    reference.mutability.is_some()
        && path
            .path
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "Context")
}

fn expand_rule_function(item: &syn::ItemFn) -> syn::Result<TokenStream2> {
    let name = &item.sig.ident;
    if !matches!(item.sig.output, ReturnType::Default) {
        return Err(syn::Error::new_spanned(
            &item.sig.output,
            "a rule has nowhere to put a result; raise an event or write a component",
        ));
    }
    let mut takes_context = false;
    let mut params = Vec::new();
    for (i, input) in item.sig.inputs.iter().enumerate() {
        let FnArg::Typed(typed) = input else {
            return Err(syn::Error::new_spanned(
                input,
                "a rule function belongs to the module, not to a type",
            ));
        };
        if i == 0 && is_context(&typed.ty) {
            takes_context = true;
            continue;
        }
        let Pat::Ident(pat) = &*typed.pat else {
            return Err(syn::Error::new_spanned(
                &typed.pat,
                "name function parameters",
            ));
        };
        params.push((pat.ident.clone(), (*typed.ty).clone()));
    }
    let label = c_string_literal(name.to_string().trim_start_matches("r#"));
    let count = params.len();
    let entries = params.iter().map(|(ident, ty)| {
        let label = c_string_literal(ident.to_string().trim_start_matches("r#"));
        let ty = static_lifetimes(ty);
        quote!(::ackee::__private::ParamEntry::new::<#ty>(#label))
    });
    let registrations = params.iter().map(|(_, ty)| {
        let ty = static_lifetimes(ty);
        quote!(<#ty as ::ackee::FunctionArg<'static>>::register_types(types);)
    });
    let conversions = params.iter().enumerate().map(|(i, (ident, ty))| {
        quote!(let #ident = <#ty as ::ackee::FunctionArg<'_>>::from_value(*args.get(#i)?)?;)
    });
    let idents = params.iter().map(|(ident, _)| ident);
    let context_arg = takes_context.then(|| quote!(ctx,));
    let vis = &item.vis;
    Ok(quote! {
        #item

        /// The declaration of the function of the same name, for `ackee::module!`'s `functions:`.
        #[allow(non_camel_case_types)]
        #[doc(hidden)]
        #vis struct #name {
            _private: (),
        }

        impl #name {
            unsafe extern "C" fn __ackee_rule_thunk(
                _object: *mut ::core::ffi::c_void,
                context: *const ::ackee::ffi::AckeeContext,
                args: *const ::ackee::ffi::AckeeValue,
                arg_count: u32,
                _out: *mut ::ackee::ffi::AckeeValue,
            ) -> ::ackee::ffi::AckeeStatus {
                // SAFETY: forwarded engine contract.
                unsafe {
                    ::ackee::__private::invoke_rule(context, args, arg_count, #label, |ctx, args| {
                        let _ = (&ctx, &args);
                        #(#conversions)*
                        #name(#context_arg #(#idents),*);
                        ::core::option::Option::Some(())
                    })
                }
            }
        }

        impl ::ackee::RuleFunction for #name {
            fn entry() -> ::ackee::__private::RuleFunctionEntry {
                static PARAMS: [::ackee::__private::ParamEntry; #count] = [#(#entries),*];
                fn register(types: &mut ::ackee::__private::TypeRegistry) {
                    let _ = &types;
                    #(#registrations)*
                }
                ::ackee::__private::RuleFunctionEntry {
                    entry: ::ackee::__private::FunctionEntry::new(
                        #label,
                        0,
                        &PARAMS,
                        0,
                        ::core::option::Option::None,
                        Self::__ackee_rule_thunk,
                    ),
                    register,
                }
            }
        }
    })
}

fn expand_functions(mut item: ItemImpl) -> syn::Result<TokenStream2> {
    if let Some((_, path, _)) = &item.trait_ {
        return Err(syn::Error::new_spanned(
            path,
            "`#[ackee::functions]` goes on an inherent `impl` block",
        ));
    }
    let self_ty = item.self_ty.clone();
    let mut entries = Vec::new();
    let mut thunks = Vec::new();
    let mut param_statics = Vec::new();
    let mut registrations = Vec::new();
    let mut rpc_methods = Vec::new();

    for impl_item in &mut item.items {
        let ImplItem::Fn(method) = impl_item else {
            continue;
        };
        let Some(position) = method
            .attrs
            .iter()
            .position(|a| a.path().is_ident("function"))
        else {
            continue;
        };
        let attr = method.attrs.remove(position);
        let (flags, is_rpc) = function_flags(&attr)?;
        let method_name = method.sig.ident.clone();
        let index = entries.len();

        let mut inputs = method.sig.inputs.iter();
        match inputs.next() {
            Some(FnArg::Receiver(_)) => {}
            _ => {
                return Err(syn::Error::new_spanned(
                    &method.sig,
                    "functions take `&self` or `&mut self`",
                ));
            }
        }
        let mut takes_context = false;
        let mut params = Vec::new();
        for (i, input) in inputs.enumerate() {
            let FnArg::Typed(typed) = input else {
                unreachable!("only the first input is a receiver");
            };
            if i == 0 && is_context(&typed.ty) {
                takes_context = true;
                continue;
            }
            let Pat::Ident(pat) = &*typed.pat else {
                return Err(syn::Error::new_spanned(
                    &typed.pat,
                    "name function parameters",
                ));
            };
            params.push((pat.ident.clone(), (*typed.ty).clone()));
        }
        let return_ty = match &method.sig.output {
            ReturnType::Default => syn::parse_quote!(()),
            ReturnType::Type(_, ty) => (**ty).clone(),
        };

        let params_static = format_ident!("__ACKEE_PARAMS_{index}");
        let param_entries = params.iter().map(|(ident, ty)| {
            let label = c_string_literal(ident.to_string().trim_start_matches("r#"));
            let ty = static_lifetimes(ty);
            quote!(::ackee::__private::ParamEntry::new::<#ty>(#label))
        });
        let count = params.len();
        param_statics.push(quote! {
            static #params_static: [::ackee::__private::ParamEntry; #count] = [#(#param_entries),*];
        });
        for (_, ty) in &params {
            let ty = static_lifetimes(ty);
            registrations
                .push(quote!(<#ty as ::ackee::FunctionArg<'static>>::register_types(types);));
        }
        registrations.push(quote!(<#return_ty as ::ackee::FunctionReturn>::register_types(types);));

        let thunk = format_ident!("__ackee_thunk_{method_name}");
        let conversions = params.iter().enumerate().map(|(i, (ident, ty))| {
            quote! {
                let #ident = <#ty as ::ackee::FunctionArg<'_>>::from_value(*args.get(#i)?)?;
            }
        });
        let arg_names = params.iter().map(|(ident, _)| ident);
        let context_arg = takes_context.then(|| quote!(ctx,));
        let label = method_name.to_string();
        if is_rpc {
            let wrapper = format_ident!("rpc_{}", label.trim_start_matches("r#"));
            let wrapper_params = params.iter().map(|(ident, ty)| quote!(#ident: #ty));
            let values = params
                .iter()
                .map(|(ident, _)| quote!(::ackee::ArgValue::arg_value(&#ident)));
            let call_args = params.iter().map(|(ident, _)| ident);
            let doc = format!(
                "Calls [`Self::{label}`] as an RPC, where its flags say it runs (running it here \
                 when that includes this machine). Call it from this component's own callbacks and \
                 functions. `false` if the engine refused the call."
            );
            rpc_methods.push(quote! {
                #[doc = #doc]
                #[allow(clippy::too_many_arguments)]
                pub fn #wrapper(&mut self, ctx: &mut ::ackee::Context<'_> #(, #wrapper_params)*) -> bool {
                    let run_here = {
                        let values: [::core::option::Option<::ackee::Value<'_>>; #count] = [#(#values),*];
                        if values.iter().any(::core::option::Option::is_none) {
                            return false;
                        }
                        let values: ::std::vec::Vec<::ackee::Value<'_>> =
                            values.into_iter().flatten().collect();
                        let component = <Self as ::ackee::Component>::NAME.to_str().unwrap_or("");
                        let entity = ctx.entity();
                        match ctx.net_call_rpc(entity, component, #label, &values) {
                            ::core::option::Option::Some(run_here) => run_here,
                            ::core::option::Option::None => return false,
                        }
                    };
                    if run_here {
                        let _ = self.#method_name(#context_arg #(#call_args),*);
                    }
                    true
                }
            });
        }
        thunks.push(quote! {
            unsafe extern "C" fn #thunk(
                object: *mut ::core::ffi::c_void,
                context: *const ::ackee::ffi::AckeeContext,
                args: *const ::ackee::ffi::AckeeValue,
                arg_count: u32,
                out: *mut ::ackee::ffi::AckeeValue,
            ) -> ::ackee::ffi::AckeeStatus {
                // SAFETY: forwarded engine contract.
                unsafe {
                    ::ackee::__private::invoke::<#self_ty>(
                        object, context, args, arg_count, out, #label,
                        |this, ctx, args| {
                            let _ = &ctx;
                            #(#conversions)*
                            let result: #return_ty = this.#method_name(#context_arg #(#arg_names),*);
                            ::core::option::Option::Some(
                                <#return_ty as ::ackee::FunctionReturn>::to_value(&result),
                            )
                        },
                    )
                }
            }
        });
        let function_name = c_string_literal(&label);
        entries.push(quote! {
            ::ackee::__private::FunctionEntry::new(
                #function_name,
                #flags,
                &#params_static,
                <#return_ty as ::ackee::FunctionReturn>::TYPE,
                <#return_ty as ::ackee::FunctionReturn>::TYPE_NAME,
                #thunk,
            )
        });
    }

    let count = entries.len();
    Ok(quote! {
        #item

        impl #self_ty {
            #(#rpc_methods)*

            #[doc(hidden)]
            pub fn __ackee_functions() -> ::ackee::__private::FunctionTable {
                #(#thunks)*
                #(#param_statics)*
                static __ACKEE_ENTRIES: [::ackee::__private::FunctionEntry; #count] = [#(#entries),*];
                fn register(types: &mut ::ackee::__private::TypeRegistry) {
                    let _ = &types;
                    #(#registrations)*
                }
                ::ackee::__private::FunctionTable {
                    entries: &__ACKEE_ENTRIES,
                    register,
                }
            }
        }
    })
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

// Every error an expander can give, called directly: the expanders take `proc_macro2` types,
// so no compiler is needed, and the stable and minimum toolchains see the same messages.
#[cfg(test)]
mod tests {
    use super::*;
    use syn::parse_quote;

    fn error_of(result: syn::Result<TokenStream2>) -> String {
        result.expect_err("the expander refuses this").to_string()
    }

    fn component(input: DeriveInput) -> String {
        error_of(expand_component(&input))
    }

    fn property(field: TokenStream2) -> String {
        component(parse_quote! { struct Door { #field } })
    }

    fn enumeration(input: DeriveInput) -> String {
        error_of(expand_enum(&input))
    }

    fn functions(item: ItemImpl) -> String {
        error_of(expand_functions(item))
    }

    #[::core::prelude::v1::test]
    fn a_component_and_a_struct_are_named_field_structs() {
        assert_eq!(
            component(parse_quote! { struct Door<T> { a: T } }),
            "Ackee Components cannot be generic"
        );
        assert_eq!(
            component(parse_quote! { enum Door { Open } }),
            "`#[derive(Component)]` only supports structs"
        );
        assert_eq!(
            component(parse_quote! { struct Door(f32); }),
            "reflected fields need names"
        );
        assert_eq!(
            error_of(expand_struct(&parse_quote! { struct Pair<T> { a: T } })),
            "Ackee Structs cannot be generic"
        );
        assert_eq!(
            error_of(expand_struct(&parse_quote! { union Pair { a: f32 } })),
            "`#[derive(Struct)]` only supports structs"
        );
        assert!(expand_component(&parse_quote! { struct Marker; }).is_ok());
    }

    #[::core::prelude::v1::test]
    fn property_options_are_checked() {
        assert_eq!(
            property(quote!(#[property(notify = 3)] health: f32)),
            "`notify` names a function: `notify = on_health`"
        );
        assert_eq!(
            property(quote!(#[property(tooltip = 3)] health: f32)),
            "expected a string"
        );
        assert_eq!(
            property(quote!(#[property(category = on)] health: f32)),
            "expected a string"
        );
        assert_eq!(
            property(quote!(#[property(range(0.0))] health: f32)),
            "expected `range(min, max)`"
        );
        assert_eq!(
            property(quote!(#[property(quantize(0.0, 1.0))] health: f32)),
            "expected `quantize(min, max, bits)`"
        );
        assert!(
            property(quote!(#[property(glowing)] health: f32))
                .starts_with("unknown property option")
        );
        assert!(
            property(quote!(#[property(replicated = true)] health: f32))
                .starts_with("unknown property option")
        );
        assert!(
            expand_component(&parse_quote! {
                struct Door {
                    #[property(replicated, notify = on_health, range(0.0, 1.0), step = 0.5,
                               tooltip = "t", category = "c", quantize(0.0, 1.0, 8),
                               save_game, transient, read_only, hidden)]
                    health: f32,
                }
            })
            .is_ok()
        );
    }

    #[::core::prelude::v1::test]
    fn events_are_declared_with_named_parameters() {
        assert!(
            expand_component(&parse_quote! {
                #[event(opened)]
                struct Door;
            })
            .is_err(),
            "an event needs its parameter list"
        );
        assert!(
            expand_component(&parse_quote! {
                #[event(opened(f32))]
                struct Door;
            })
            .is_err(),
            "event parameters are named"
        );
        assert!(
            expand_component(&parse_quote! {
                #[event(opened(speed: f32), closed())]
                struct Door;
            })
            .is_ok()
        );
    }

    #[::core::prelude::v1::test]
    fn an_enum_is_a_plain_repr_i32_enum() {
        assert_eq!(
            enumeration(parse_quote! { #[repr(i32)] struct State; }),
            "`#[derive(Enum)]` only supports enums"
        );
        assert_eq!(
            enumeration(parse_quote! { #[repr(i32)] enum State<T> { A(T) } }),
            "Ackee enums cannot be generic"
        );
        assert_eq!(
            enumeration(parse_quote! { enum State { A } }),
            "Ackee enums need `#[repr(i32)]` (the engine stores them as i32)"
        );
        assert_eq!(
            enumeration(parse_quote! { #[repr(u8)] enum State { A } }),
            "Ackee enums need `#[repr(i32)]` (the engine stores them as i32)"
        );
        assert_eq!(
            enumeration(parse_quote! { #[repr(i32)] enum State { A(f32) } }),
            "Ackee enum variants can't have fields"
        );
        assert_eq!(
            enumeration(parse_quote! { #[repr(i32)] enum State { A = 1 + 1 } }),
            "use an integer literal discriminant"
        );
        assert_eq!(
            enumeration(parse_quote! { #[repr(i32)] enum State { A = 3_000_000_000 } }),
            "discriminant doesn't fit in i32"
        );
        assert_eq!(
            enumeration(parse_quote! { #[repr(i32)] enum State { A = 2147483647, B } }),
            "discriminant doesn't fit in i32"
        );
        assert_eq!(
            enumeration(parse_quote! { #[repr(i32)] enum State {} }),
            "Ackee enums need at least one variant"
        );
        assert!(expand_enum(&parse_quote! { #[repr(i32)] enum State { A = -1, B } }).is_ok());
    }

    #[::core::prelude::v1::test]
    fn functions_go_on_inherent_impls_with_a_receiver_and_named_parameters() {
        assert_eq!(
            functions(parse_quote! { impl Clone for Door { fn clone(&self) -> Self { todo!() } } }),
            "`#[ackee::functions]` goes on an inherent `impl` block"
        );
        assert_eq!(
            functions(parse_quote! { impl Door { #[function] fn open() {} } }),
            "functions take `&self` or `&mut self`"
        );
        assert_eq!(
            functions(
                parse_quote! { impl Door { #[function] fn open(&self, (a, b): (f32, f32)) {} } }
            ),
            "name function parameters"
        );
        assert!(
            functions(parse_quote! { impl Door { #[function(fast)] fn open(&self) {} } })
                .starts_with("unknown function option")
        );
        assert!(
            functions(parse_quote! { impl Door { #[function(speed = 1)] fn open(&self) {} } })
                .starts_with("unknown function option")
        );
        assert_eq!(
            functions(parse_quote! { impl Door { #[function(rpc = everyone)] fn open(&self) {} } }),
            "`rpc` is `server`, `client` or `multicast`"
        );
        assert_eq!(
            functions(parse_quote! { impl Door { #[function(rpc = 1)] fn open(&self) {} } }),
            "`rpc` is `server`, `client` or `multicast`"
        );
        assert!(
            expand_functions(parse_quote! {
                impl Door {
                    #[function(pure, graph, rpc = server, reliable)]
                    fn open(&mut self, ctx: &mut Context<'_>, speed: f32) -> bool { true }
                    fn helper(&self) {}
                }
            })
            .is_ok()
        );
    }
}
