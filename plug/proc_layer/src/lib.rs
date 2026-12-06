//! Provides the macros of `plug`. Use them through `plug::prelude::*`.

use proc_macro::TokenStream;
use quote::{format_ident, quote};
use syn::{
    Token,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
    spanned::Spanned,
};


#[derive(Default)]
struct LayerArgs
{
    dispatch: Option<syn::Type>,
    error: Option<syn::Type>,
    response: Option<syn::Type>,
    init: Option<syn::ExprPath>,
    start: Option<syn::ExprPath>,
    spawn: Option<syn::ExprPath>,
    shutdown: Option<syn::ExprPath>,
}


impl Parse for LayerArgs
{
    fn parse(input: ParseStream) -> syn::Result<Self>
    {
        let mut args = Self::default();

        while !input.is_empty()
        {
            let key: syn::Ident = input.parse()?;

            if !input.peek(Token![=])
            {
                let message = match key == "dispatch"
                {
                    true =>
                    {
                        "`dispatch` needs the event type of the registry: `#[layer(dispatch = MyEvent)]`"
                    }
                    false => "expected `key = value`",
                };

                return Err(syn::Error::new(key.span(), message));
            }

            input.parse::<Token![=]>()?;

            let duplicate = match key.to_string().as_str()
            {
                "dispatch" => args.dispatch.replace(input.parse()?).is_some(),
                "error" => args.error.replace(input.parse()?).is_some(),
                "response" => args.response.replace(input.parse()?).is_some(),
                "init" => args.init.replace(input.parse()?).is_some(),
                "start" => args.start.replace(input.parse()?).is_some(),
                "spawn" => args.spawn.replace(input.parse()?).is_some(),
                "shutdown" => args.shutdown.replace(input.parse()?).is_some(),
                _ =>
                {
                    return Err(syn::Error::new(
                        key.span(),
                        "unknown argument, expected one of `dispatch`, `error`, `response`, `init`, `start`, `spawn`, `shutdown`",
                    ));
                }
            };

            if duplicate
            {
                return Err(syn::Error::new(
                    key.span(),
                    format!("`{key}` is given more than once"),
                ));
            }

            if !input.is_empty()
            {
                input.parse::<Token![,]>()?;
            }
        }

        if args.dispatch.is_none()
            && let Some(ty) = args.error.as_ref().or(args.response.as_ref())
        {
            return Err(syn::Error::new(
                ty.span(),
                "`error` and `response` only apply to dispatching layers, add `dispatch = EventType`",
            ));
        }

        Ok(args)
    }
}


enum Role
{
    Dependency(syn::Type),
    Subscription
    {
        event: syn::Type,
        capacity: Option<syn::Expr>,
    },
    Registry,
    Threads,
    Provided(syn::Type),
    ProvidedLayer(syn::Type),
    Value(syn::Expr),
    Default,
}


struct LayerField
{
    member: syn::Member,
    binding: syn::Ident,
    role: Role,
}


/// Returns `T` if the last path segment of `ty` is `name<T>`.
fn generic_arg_of<'a>(ty: &'a syn::Type, name: &str) -> Option<&'a syn::Type>
{
    let syn::Type::Path(path) = ty
    else
    {
        return None;
    };

    let segment = path.path.segments.last()?;

    if segment.ident != name
    {
        return None;
    }

    let syn::PathArguments::AngleBracketed(args) = &segment.arguments
    else
    {
        return None;
    };

    match args.args.iter().collect::<Vec<_>>().as_slice()
    {
        [syn::GenericArgument::Type(ty)] => Some(ty),
        _ => None,
    }
}


/// Determines the role of `field` and removes the attributes of this macro from it.
fn analyze_field(index: usize, field: &mut syn::Field) -> syn::Result<LayerField>
{
    let mut value = None;
    let mut event = None;
    let mut provided = None;
    let mut error = None;

    field.attrs.retain(|attr| {
        let path = attr.path();

        let result = if path.is_ident("value")
        {
            match &attr.meta
            {
                syn::Meta::NameValue(nv) =>
                {
                    value = Some(nv.value.clone());
                    Ok(())
                }
                syn::Meta::Path(_) | syn::Meta::List(_) =>
                {
                    Err(syn::Error::new(attr.span(), "expected `#[value = expression]`"))
                }
            }
        }
        else if path.is_ident("event")
        {
            let mut capacity = None;

            attr.parse_nested_meta(|meta| {
                if !meta.path.is_ident("capacity")
                {
                    return Err(meta.error("unknown event option, expected `capacity = ..`"));
                }

                capacity = Some(meta.value()?.parse()?);
                Ok(())
            })
            .map(|()| event = Some((attr.span(), capacity)))
        }
        else if path.is_ident("provided")
        {
            match &attr.meta
            {
                syn::Meta::Path(_) =>
                {
                    provided = Some(attr.span());
                    Ok(())
                }
                syn::Meta::NameValue(_) | syn::Meta::List(_) =>
                {
                    Err(syn::Error::new(attr.span(), "expected `#[provided]`"))
                }
            }
        }
        else if path.is_ident("layer")
        {
            Err(syn::Error::new(
                attr.span(),
                "`#[layer]` is no longer needed on fields: dependencies are fields of type `Layer<T>`",
            ))
        }
        else if path.is_ident("default")
        {
            Err(syn::Error::new(
                attr.span(),
                "`#[default]` is no longer needed: fields without attribute are initialized with `Default::default()`",
            ))
        }
        else
        {
            return true;
        };

        if let Err(e) = result
        {
            error.get_or_insert(e);
        }

        false
    });

    if let Some(error) = error
    {
        return Err(error);
    }

    if let Some(span) = provided
    {
        if value.is_some() || event.is_some()
        {
            return Err(syn::Error::new(
                span,
                "`#[provided]` can not be combined with `#[value]` or `#[event]`",
            ));
        }

        let role = match generic_arg_of(&field.ty, "Layer")
        {
            Some(ty) => Role::ProvidedLayer(ty.clone()),
            None => Role::Provided(field.ty.clone()),
        };

        return Ok(field_with_role(index, field, role));
    }

    let is_registry_ref = match &field.ty
    {
        syn::Type::Path(path) =>
        {
            path.qself.is_none()
                && path
                    .path
                    .segments
                    .last()
                    .is_some_and(|s| s.ident == "RegistryRef" && s.arguments.is_none())
        }
        _ => false,
    };

    let role = match (value, event)
    {
        (Some(_), Some((span, _))) =>
        {
            return Err(syn::Error::new(
                span,
                "a field can not have both `#[value]` and `#[event]`",
            ));
        }

        (Some(expr), None) => Role::Value(expr),

        (None, event) =>
        {
            if let Some(event_ty) = generic_arg_of(&field.ty, "EventSubscriber")
            {
                Role::Subscription {
                    event: event_ty.clone(),
                    capacity: event.and_then(|(_, capacity)| capacity),
                }
            }
            else if let Some((span, _)) = event
            {
                return Err(syn::Error::new(
                    span,
                    "`#[event]` can only be used on fields of type `EventSubscriber<E>`",
                ));
            }
            else if is_registry_ref
            {
                Role::Registry
            }
            else if generic_arg_of(&field.ty, "Threads").is_some()
            {
                Role::Threads
            }
            else if let Some(dependency) = generic_arg_of(&field.ty, "Layer")
            {
                Role::Dependency(dependency.clone())
            }
            else
            {
                Role::Default
            }
        }
    };

    Ok(field_with_role(index, field, role))
}


fn field_with_role(index: usize, field: &syn::Field, role: Role) -> LayerField
{
    let (member, binding) = match &field.ident
    {
        Some(ident) => (syn::Member::Named(ident.clone()), ident.clone()),
        None =>
        {
            (
                syn::Member::Unnamed(syn::Index::from(index)),
                format_ident!("__field{}", index),
            )
        }
    };

    LayerField {
        member,
        binding,
        role,
    }
}


fn expand_layer(args: LayerArgs, mut item: syn::ItemStruct)
-> syn::Result<proc_macro2::TokenStream>
{
    let LayerArgs {
        dispatch,
        error,
        response,
        init,
        start,
        spawn,
        shutdown,
    } = args;

    let mut fields = Vec::new();
    for (index, field) in item.fields.iter_mut().enumerate()
    {
        fields.push(analyze_field(index, field)?);
    }

    let name = &item.ident;
    let p = quote! { ::plug::__private };
    let mut impl_generics = item.generics.clone();

    // Layers without `dispatch` work in any registry, so the registry types become generic.
    let (event, error, response) = match &dispatch
    {
        Some(event) =>
        {
            let unit: syn::Type = syn::parse_quote! { () };
            (
                quote! { #event },
                error.unwrap_or(unit.clone()),
                response.unwrap_or(unit),
            )
        }

        None =>
        {
            impl_generics
                .params
                .push(syn::parse_quote! { __PlugE: 'static });
            impl_generics
                .params
                .push(syn::parse_quote! { __PlugErr: 'static });
            impl_generics
                .params
                .push(syn::parse_quote! { __PlugRes: 'static });

            let where_clause = impl_generics.make_where_clause();
            for LayerField { role, .. } in &fields
            {
                if let Role::Dependency(ty) = role
                {
                    where_clause
                        .predicates
                        .push(syn::parse_quote! { #ty: #p::ConstructLayer<__PlugE, __PlugErr, __PlugRes> });
                }
            }

            (
                quote! { __PlugE },
                syn::parse_quote! { __PlugErr },
                syn::parse_quote! { __PlugRes },
            )
        }
    };

    let (impl_generics, _, where_clause) = impl_generics.split_for_impl();
    let (_, ty_generics, _) = item.generics.split_for_impl();

    // Values are bound last, so `#[value = ..]` can use dependencies and earlier fields.
    let mut early_bindings = Vec::new();
    let mut late_bindings = Vec::new();
    let mut deps = Vec::new();

    for LayerField { binding, role, .. } in &fields
    {
        match role
        {
            Role::Dependency(ty) =>
            {
                early_bindings.push(quote! { let #binding = reg.require::<#ty>(); });
                deps.push(quote! { #p::LayerInfo::new::<#ty>() });
            }

            Role::Subscription { event, capacity } =>
            {
                let subscribe = match capacity
                {
                    Some(capacity) => quote! { subscribe_with_capacity(#capacity) },
                    None => quote! { subscribe() },
                };

                early_bindings.push(
                    quote! { let #binding = reg.require::<#p::EventEmitter<#event>>().#subscribe; },
                );
                deps.push(quote! { #p::LayerInfo::new::<#p::EventEmitter<#event>>() });
            }

            Role::Registry => early_bindings.push(quote! { let #binding = reg.downgrade(); }),
            Role::Threads =>
            {
                early_bindings.push(quote! { let #binding = #p::Threads::new(reg.downgrade()); })
            }
            Role::ProvidedLayer(ty) =>
            {
                early_bindings.push(quote! { let #binding = #p::provided::<#ty, _, _, _>(reg); })
            }
            Role::Provided(ty) =>
            {
                early_bindings.push(quote! {
                    let #binding = <#ty as ::std::clone::Clone>::clone(&*#p::provided::<#ty, _, _, _>(reg));
                })
            }
            Role::Value(expr) => late_bindings.push(quote! { let #binding = #expr; }),
            Role::Default => late_bindings.push(quote! { let #binding = #p::Default::default(); }),
        }
    }

    let mut members = Vec::new();
    let mut bindings = Vec::new();
    for LayerField {
        member, binding, ..
    } in &fields
    {
        members.push(member);
        bindings.push(binding);
    }

    let construct_body = match &init
    {
        Some(init) =>
        {
            quote! {
                let mut __plug_layer = Self { #(#members: #bindings),* };
                #init(&mut __plug_layer);
                __plug_layer
            }
        }

        None => quote! { Self { #(#members: #bindings),* } },
    };

    let dispatcher = dispatch.as_ref().map(|_| {
        quote! {
            fn dispatcher() -> ::std::option::Option<#p::DispatchFn<Self, #event, #error, #response>>
            {
                ::std::option::Option::Some(<Self as #p::Dispatch<#event>>::dispatch)
            }
        }
    });

    let on_start = start.as_ref().map(|start| {
        quote! {
            fn on_start(me: &#p::Layer<Self>)
            {
                #start(me)
            }
        }
    });

    let runner = spawn.as_ref().map(|spawn| {
        quote! {
            fn runner() -> ::std::option::Option<fn(&#p::Layer<Self>)>
            {
                ::std::option::Option::Some(|me: &#p::Layer<Self>| #spawn(me))
            }
        }
    });

    // Closing the subscribers ends threads waiting in `recv`, so the registry can join them.
    let mut closes = Vec::new();
    for LayerField { member, role, .. } in &fields
    {
        if let Role::Subscription { .. } = role
        {
            closes.push(quote! { self.#member.close(); });
        }
    }

    let user_shutdown = shutdown
        .as_ref()
        .map(|shutdown| quote! { #shutdown(self); });
    let on_shutdown = (!closes.is_empty() || user_shutdown.is_some()).then(|| {
        quote! {
            fn on_shutdown(&self)
            {
                #(#closes)*
                #user_shutdown
            }
        }
    });

    Ok(quote! {
        #item

        impl #impl_generics #p::ConstructLayer<#event, #error, #response> for #name #ty_generics #where_clause
        {
            #[allow(unused_variables)]
            fn construct(reg: &#p::Registry<#event, #error, #response>) -> Self
            {
                #(#early_bindings)*
                #(#late_bindings)*
                #construct_body
            }

            fn deps() -> #p::Vec<#p::LayerInfo<#event, #error, #response>>
            {
                ::std::vec![#(#deps),*]
            }

            #dispatcher
            #on_start
            #runner
            #on_shutdown
        }
    })
}


/// Turns a struct into a layer by implementing `ConstructLayer` for it.
///
/// The type of a field determines what it is initialized with:
///
/// * `Layer<T>`: the layer `T`, which becomes a dependency.
/// * `EventSubscriber<E>`: a subscription to `EventEmitter<E>`. `#[event(capacity = N)]` sets
///   the queue size.
/// * `RegistryRef`: a weak handle to the registry.
/// * `Threads<Self>`: spawns threads with a handle to the layer, joined when it shuts down.
/// * `#[provided]`: a value given to `RegistryBuilder::provide`. A `Layer<T>` field gets the
///   provided `T`, any other field a clone of the provided value of its type.
/// * `#[value = expr]`: `expr`, which can use `reg`, dependencies, subscriptions and the fields
///   declared before it.
/// * Any other field: `Default::default()`.
///
/// Arguments:
///
/// * `dispatch = E` makes the layer receive the events of a `Registry<E>` through its
///   `Dispatch<E>` implementation. `error = Err` and `response = Res` set the other registry
///   types, both default to `()`. Layers without `dispatch` work in any registry.
/// * `init = path` calls `path(&mut layer)` after construction, before the layer is in the
///   registry.
/// * `start = path` calls `path(&Layer<Self>)` once the registry is built. `path` can also take
///   `&self`.
/// * `spawn = path` calls `path(&Layer<Self>)` on a new thread after `start`. The thread is joined
///   when the registry shuts down. `path` can also take `&self`.
/// * `shutdown = path` calls `path(&layer)` when the registry shuts down.
///
/// On shutdown, all `EventSubscriber` fields are closed before `shutdown` runs, so loops waiting
/// in `recv` end.
///
/// # Examples
///
/// ```ignore
/// #[layer(dispatch = AppEvent, spawn = Self::run, shutdown = Self::stop)]
/// pub struct Users
/// {
///     db: Layer<Db>,
///     logins: EventSubscriber<Login>,
///     threads: Threads<Self>,
///     #[provided]
///     config: Config,
///     #[value = Cache::for_db(&db)]
///     cache: Cache,
///     count: AtomicUsize,
/// }
/// ```
#[proc_macro_attribute]
pub fn layer(attr: TokenStream, input: TokenStream) -> TokenStream
{
    let args = syn::parse_macro_input!(attr as LayerArgs);
    let item = syn::parse_macro_input!(input as syn::ItemStruct);

    expand_layer(args, item)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}


struct RegistryArgs
{
    generics: Option<syn::AngleBracketedGenericArguments>,
    layers: Punctuated<syn::Type, Token![,]>,
}


impl Parse for RegistryArgs
{
    fn parse(input: ParseStream) -> syn::Result<Self>
    {
        let generics = match input.peek(Token![<])
        {
            true => Some(input.parse()?),
            false => None,
        };

        Ok(Self {
            generics,
            layers: Punctuated::parse_terminated(input)?,
        })
    }
}


/// Builds a registry from the given layers and all of their dependencies.
///
/// `registry![A, B]` builds a `Registry` without dispatching. The registry types can be given
/// in angle brackets: `registry![<AppEvent> A, B]` or `registry![<AppEvent, Err, Res> A, B]`.
///
/// # Panics
///
/// Panics if the dependencies form a cycle. `Registry::builder()` returns an error instead.
#[proc_macro]
pub fn registry(input: TokenStream) -> TokenStream
{
    let RegistryArgs { generics, layers } = syn::parse_macro_input!(input as RegistryArgs);
    let p = quote! { ::plug::__private };

    let generics = match generics
    {
        Some(generics) => quote! { #generics },
        None => quote! { <#p::NoDispatch> },
    };

    let layers = layers.iter();

    quote! {
        #p::Registry::#generics::builder()
            #(.with::<#layers>())*
            .build()
            .unwrap_or_else(|err| ::std::panic!("failed to build registry: {}", err))
    }
    .into()
}
