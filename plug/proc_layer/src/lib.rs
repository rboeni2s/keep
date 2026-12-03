//! Macros for `plug`. Use them through `plug::prelude::*`.

use proc_macro::TokenStream;
use quote::{format_ident, quote};
use syn::{
    Token,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
    spanned::Spanned,
};


/// Arguments of `#[layer(..)]`
#[derive(Default)]
struct LayerArgs
{
    /// `dispatch = EventType`: the layer receives the registry's events through its `Dispatch` impl
    dispatch: Option<syn::Type>,
    /// `error = ErrorType` (requires `dispatch`)
    error: Option<syn::Type>,
    /// `response = ResponseType` (requires `dispatch`)
    response: Option<syn::Type>,
    /// `init = path`: called as `path(&mut layer)` after the layer was constructed
    init: Option<syn::ExprPath>,
    /// `shutdown = path`: called as `path(&layer)` when the registry shuts down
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
                let hint = if key == "dispatch"
                {
                    "`dispatch` needs the event type of the registry: `#[layer(dispatch = MyEvent)]`"
                }
                else
                {
                    "expected `key = value`"
                };

                return Err(syn::Error::new(key.span(), hint));
            }

            input.parse::<Token![=]>()?;

            let duplicate = match key.to_string().as_str()
            {
                "dispatch" => args.dispatch.replace(input.parse()?).is_some(),
                "error" => args.error.replace(input.parse()?).is_some(),
                "response" => args.response.replace(input.parse()?).is_some(),
                "init" => args.init.replace(input.parse()?).is_some(),
                "shutdown" => args.shutdown.replace(input.parse()?).is_some(),
                _ =>
                {
                    return Err(syn::Error::new(
                        key.span(),
                        "unknown argument, expected one of `dispatch`, `error`, `response`, `init`, `shutdown`",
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


/// How a field of a layer is initialized
enum Role
{
    /// `Layer<T>`: a dependency, taken from the registry
    Dependency(syn::Type),
    /// `EventSubscriber<E>`: subscribes to `EventEmitter<E>`
    Subscription
    {
        event: syn::Type,
        capacity: Option<syn::Expr>,
    },
    /// `RegistryRef`: a weak handle to the registry
    Registry,
    /// `#[value = expr]`
    Value(syn::Expr),
    /// Any other field: `Default::default()`
    Default,
}


struct LayerField
{
    member: syn::Member,
    binding: syn::Ident,
    role: Role,
}


/// Returns `T` if `ty` is `Name<T>` (the last path segment is `Name` with a single type argument)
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


/// Returns true if `ty` is `RegistryRef` (the last path segment, without arguments)
fn is_registry_ref(ty: &syn::Type) -> bool
{
    matches!(
        ty,
        syn::Type::Path(path)
            if path.qself.is_none()
            && path.path.segments.last().is_some_and(|s| s.ident == "RegistryRef" && s.arguments.is_none())
    )
}


/// Parses `#[event(capacity = expr)]`
fn parse_event_attr(attr: &syn::Attribute) -> syn::Result<Option<syn::Expr>>
{
    let mut capacity = None;

    attr.parse_nested_meta(|meta| {
        if meta.path.is_ident("capacity")
        {
            capacity = Some(meta.value()?.parse()?);
            Ok(())
        }
        else
        {
            Err(meta.error("unknown event option, expected `capacity = ..`"))
        }
    })?;

    Ok(capacity)
}


/// Determines the role of `field` and removes the attributes that belong to this macro from it.
fn analyze_field(index: usize, field: &mut syn::Field) -> syn::Result<LayerField>
{
    let mut value = None;
    let mut event = None;
    let mut error = None;

    field.attrs.retain(|attr| {
        let path = attr.path();

        let result = if path.is_ident("value")
        {
            match &attr.meta
            {
                syn::Meta::NameValue(nv) => Ok(value = Some(nv.value.clone())),
                _ => Err(syn::Error::new(attr.span(), "expected `#[value = expression]`")),
            }
        }
        else if path.is_ident("event")
        {
            parse_event_attr(attr).map(|capacity| event = Some((attr.span(), capacity)))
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
            else if is_registry_ref(&field.ty)
            {
                Role::Registry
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

    Ok(LayerField {
        member,
        binding,
        role,
    })
}


fn expand_layer(args: LayerArgs, mut item: syn::ItemStruct)
-> syn::Result<proc_macro2::TokenStream>
{
    let fields = item
        .fields
        .iter_mut()
        .enumerate()
        .map(|(index, field)| analyze_field(index, field))
        .collect::<syn::Result<Vec<_>>>()?;

    let name = &item.ident;
    let p = quote! { ::plug::__private };

    // The registry types: concrete for dispatching layers, otherwise the layer works in any registry
    let (event, error, response) = match &args.dispatch
    {
        Some(event) =>
        {
            let unit: syn::Type = syn::parse_quote! { () };
            (
                quote! { #event },
                args.error.clone().unwrap_or(unit.clone()),
                args.response.clone().unwrap_or(unit),
            )
        }

        None =>
        {
            (
                quote! { __PlugE },
                syn::parse_quote! { __PlugErr },
                syn::parse_quote! { __PlugRes },
            )
        }
    };

    let mut impl_generics = item.generics.clone();

    if args.dispatch.is_none()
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

        // A layer that works in any registry needs dependencies that work in that registry, too
        let where_clause = impl_generics.make_where_clause();

        for field in &fields
        {
            if let Role::Dependency(ty) = &field.role
            {
                where_clause.predicates.push(
                    syn::parse_quote! { #ty: #p::ConstructLayer<__PlugE, __PlugErr, __PlugRes> },
                );
            }
        }
    }

    let (impl_generics, _, where_clause) = impl_generics.split_for_impl();
    let (_, ty_generics, _) = item.generics.split_for_impl();

    // Dependencies and subscriptions first, then all other fields in declaration order,
    // so `#[value = ..]` expressions can use `reg`, dependencies and earlier fields.
    let mut bindings = Vec::new();
    let mut deps = Vec::new();

    for field in fields.iter().filter(|f| {
        matches!(
            f.role,
            Role::Dependency(_) | Role::Subscription { .. } | Role::Registry
        )
    })
    {
        let binding = &field.binding;

        match &field.role
        {
            Role::Dependency(ty) =>
            {
                bindings.push(quote! { let #binding = reg.require::<#ty>(); });
                deps.push(quote! { #p::LayerInfo::new::<#ty>() });
            }

            Role::Subscription { event, capacity } =>
            {
                let subscribe = match capacity
                {
                    Some(capacity) => quote! { subscribe_with_capacity(#capacity) },
                    None => quote! { subscribe() },
                };

                bindings.push(
                    quote! { let #binding = reg.require::<#p::EventEmitter<#event>>().#subscribe; },
                );
                deps.push(quote! { #p::LayerInfo::new::<#p::EventEmitter<#event>>() });
            }

            Role::Registry => bindings.push(quote! { let #binding = reg.downgrade(); }),

            _ => unreachable!(),
        }
    }

    for field in &fields
    {
        let binding = &field.binding;

        match &field.role
        {
            Role::Value(expr) => bindings.push(quote! { let #binding = #expr; }),
            Role::Default => bindings.push(quote! { let #binding = #p::Default::default(); }),
            _ =>
            {}
        }
    }

    let members = fields.iter().map(|f| &f.member);
    let field_bindings = fields.iter().map(|f| &f.binding);

    let construct_body = match &args.init
    {
        Some(init) =>
        {
            quote! {
                let mut __plug_layer = Self { #(#members: #field_bindings),* };
                #init(&mut __plug_layer);
                __plug_layer
            }
        }

        None => quote! { Self { #(#members: #field_bindings),* } },
    };

    let dispatcher = args.dispatch.as_ref().map(|_| {
        quote! {
            fn dispatcher() -> ::std::option::Option<#p::DispatchFn<Self, #event, #error, #response>>
            {
                ::std::option::Option::Some(<Self as #p::Dispatch<#event>>::dispatch)
            }
        }
    });

    let on_shutdown = args.shutdown.as_ref().map(|shutdown| {
        quote! {
            fn on_shutdown(&self)
            {
                #shutdown(self)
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
                #(#bindings)*
                #construct_body
            }

            fn deps() -> #p::Vec<#p::LayerInfo<#event, #error, #response>>
            {
                ::std::vec![#(#deps),*]
            }

            #dispatcher
            #on_shutdown
        }
    })
}


/// Turns a struct into a layer that can be built by a registry (implements `ConstructLayer`).
///
/// The role of every field is determined by its type:
/// * `Layer<T>`: a dependency on the layer `T`, taken from the registry.
/// * `EventSubscriber<E>`: a subscription to `EventEmitter<E>`. The queue size can be
///   set with `#[event(capacity = 256)]`.
/// * `RegistryRef`: a weak handle to the registry, to look up other layers at runtime.
/// * `#[value = expr]`: initialized with `expr`. The expression can use `reg` (the registry),
///   dependencies, subscriptions and all fields declared before it.
/// * Any other field is initialized with `Default::default()`.
///
/// Arguments:
/// * `dispatch = E`: the layer receives the events of a `Registry<E>` through its `Dispatch<E>`
///   implementation. `error = Err` and `response = Res` set the other registry types (default `()`).
///   Layers without `dispatch` can be used in any registry.
/// * `init = path`: called as `path(&mut layer)` after construction.
/// * `shutdown = path`: called as `path(&layer)` when the registry shuts down.
///
/// ```ignore
/// #[layer(dispatch = AppEvent, shutdown = Self::stop)]
/// pub struct Users
/// {
///     db: Layer<Db>,
///     logins: EventSubscriber<Login>,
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


/// Arguments of `registry![..]`: `[<E, Err, Res>] Layer, Layer, ..`
struct RegistryArgs
{
    generics: Option<syn::AngleBracketedGenericArguments>,
    layers: Punctuated<syn::Type, Token![,]>,
}


impl Parse for RegistryArgs
{
    fn parse(input: ParseStream) -> syn::Result<Self>
    {
        let generics = if input.peek(Token![<])
        {
            Some(input.parse()?)
        }
        else
        {
            None
        };

        Ok(Self {
            generics,
            layers: Punctuated::parse_terminated(input)?,
        })
    }
}


/// Builds a registry from the given layers and all of their dependencies.
///
/// * `registry![A, B]` builds a `Registry` (without dispatching).
/// * `registry![<AppEvent> A, B]` builds a `Registry<AppEvent>`,
///   `registry![<AppEvent, Err, Res> A, B]` a `Registry<AppEvent, Err, Res>`.
///
/// Panics if the dependencies form a cycle. Use `Registry::builder()` to handle that error.
#[proc_macro]
pub fn registry(input: TokenStream) -> TokenStream
{
    let RegistryArgs { generics, layers } = syn::parse_macro_input!(input as RegistryArgs);
    let p = quote! { ::plug::__private };

    let generics = generics
        .map(|g| quote! { #g })
        .unwrap_or(quote! { <#p::NoDispatch> });

    let layers = layers.iter();

    quote! {
        #p::Registry::#generics::builder()
            #(.with::<#layers>())*
            .build()
            .unwrap_or_else(|err| ::std::panic!("failed to build registry: {}", err))
    }
    .into()
}
