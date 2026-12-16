//! The `#[instrument]` attribute for `tracking`.
//!
//! Use it through `tracking`, which re-exports it as `tracking::instrument`.

use proc_macro::TokenStream;
use proc_macro2::{Ident, Span, TokenStream as TokenStream2, TokenTree};
use quote::{ToTokens, quote, quote_spanned};
use syn::ext::IdentExt;
use syn::meta::ParseNestedMeta;
use syn::spanned::Spanned;
use syn::{Block, Expr, ItemFn, LitBool, ReturnType, Token, Type, parse_macro_input, token};

/// Runs a function inside a task.
///
/// The task is named after the function, and its parent is the caller's current task. It
/// is current while the function runs, so tasks started in the function nest under it.
///
/// ```
/// #[tracking::instrument(fields(path))]
/// fn load(path: &str) -> std::io::Result<String> {
///     std::fs::read_to_string(path)
/// }
/// ```
///
/// If the function returns a `Result`, the task fails when it returns `Err`, with the
/// error's `Display` output as the reason. The return type counts as a `Result` if its
/// last path segment is `Result`, like `io::Result<()>` or `anyhow::Result<()>`.
///
/// # Options
///
/// - `name = "..."` names the task. The default is the function's name.
/// - `fields(arg, key = expr)` adds fields. `arg` records the argument `arg`, and
///   `key = expr` records an expression. A value can be a number, a boolean, a string or a
///   path, or a reference to one. Fields are only evaluated when a subscriber is installed.
/// - `total = expr` sets the total number of steps. Call `tracking::inc` in the body to
///   advance it. `unit = "..."` sets the unit of the steps, like `"B"` for bytes.
/// - `measure` makes the task a measured region.
/// - `parent = expr` makes the task a child of the task `expr` instead of the current
///   task.
/// - `ret(metric = "...")` records the return value as a metric of the task. It also takes
///   `unit = "..."` and `higher_is_better` or `lower_is_better`. The value can be a number,
///   or a `Duration`, which is recorded in seconds. If the function returns a `Result`, the
///   `Ok` value is recorded.
/// - `err` handles the return value as a `Result`, for an alias with another name.
///   `err = false` stops `Err` from failing the task.
///
/// ```
/// use std::time::{Duration, Instant};
///
/// # struct Dataset;
/// # impl Dataset {
/// #     fn len(&self) -> usize { 3 }
/// #     fn iter(&self) -> impl Iterator<Item = u32> { 0..3 }
/// # }
/// # fn step(_: u32) -> Result<(), std::io::Error> { Ok(()) }
/// #[tracking::instrument(name = "epoch", fields(index = epoch), total = data.len())]
/// fn train_epoch(data: &Dataset, epoch: u64) -> Result<(), std::io::Error> {
///     for batch in data.iter() {
///         step(batch)?;
///         tracking::inc(1);
///     }
///     Ok(())
/// }
///
/// #[tracking::instrument(ret(metric = "accuracy", higher_is_better))]
/// fn evaluate(data: &Dataset) -> f64 {
///     0.93
/// }
///
/// #[tracking::instrument(measure, fields(size), ret(metric = "time", unit = "s", lower_is_better))]
/// fn bench_matmul(size: usize) -> Duration {
///     let start = Instant::now();
///     // ...
///     start.elapsed()
/// }
/// ```
///
/// # Async functions
///
/// The task of an `async fn` starts when the future is first polled, as a child of the
/// task that is current then, and it is current whenever the future is polled. If the
/// future is dropped before it finishes, the task ends as cancelled. A future
/// that is awaited where it is created gets the caller's task as its parent. To keep that
/// parent for a future spawned elsewhere, instrument it with `in_current_task`:
///
/// ```
/// use tracking::Instrument;
///
/// #[tracking::instrument(fields(url))]
/// async fn download(url: &str) -> Result<Vec<u8>, std::io::Error> {
///     Ok(Vec::new())
/// }
///
/// # fn spawn<F>(_: F) {}
/// spawn(download("https://example.com").in_current_task());
/// ```
#[proc_macro_attribute]
pub fn instrument(args: TokenStream, item: TokenStream) -> TokenStream {
    let mut options = Options::default();
    let parser = syn::meta::parser(|meta| options.parse(meta));
    parse_macro_input!(args with parser);
    let function = parse_macro_input!(item as ItemFn);
    expand(options, function)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

#[derive(Default)]
struct Options {
    name: Option<Expr>,
    fields: Vec<(String, Expr)>,
    total: Option<Expr>,
    unit: Option<Expr>,
    parent: Option<Expr>,
    measure: bool,
    err: Option<bool>,
    ret: Option<Ret>,
}

struct Ret {
    metric: Expr,
    unit: Option<Expr>,
    direction: Option<Ident>,
}

impl Options {
    fn parse(&mut self, meta: ParseNestedMeta) -> syn::Result<()> {
        let Some(key) = meta.path.get_ident() else {
            return Err(meta.error("expected an option, like `name` or `fields`"));
        };
        match key.to_string().as_str() {
            "name" => set(&meta, &mut self.name, meta.value()?.parse()?),
            "total" => set(&meta, &mut self.total, meta.value()?.parse()?),
            "unit" => set(&meta, &mut self.unit, meta.value()?.parse()?),
            "parent" => set(&meta, &mut self.parent, meta.value()?.parse()?),
            "measure" => {
                self.measure = true;
                Ok(())
            }
            "err" => {
                let on = if meta.input.peek(Token![=]) {
                    meta.value()?.parse::<LitBool>()?.value
                } else {
                    true
                };
                set(&meta, &mut self.err, on)
            }
            "fields" => meta.parse_nested_meta(|field| {
                let ident = field.path.require_ident()?;
                let value = if field.input.peek(Token![=]) {
                    field.value()?.parse()?
                } else {
                    syn::parse_quote!(#ident)
                };
                self.fields.push((ident.unraw().to_string(), value));
                Ok(())
            }),
            "ret" => {
                if !meta.input.peek(token::Paren) {
                    return Err(meta.error("expected `ret(metric = \"...\")`"));
                }
                let ret = parse_ret(&meta)?;
                set(&meta, &mut self.ret, ret)
            }
            _ => Err(meta.error(
                "expected `name`, `fields`, `total`, `unit`, `measure`, `parent`, `ret` or `err`",
            )),
        }
    }
}

fn parse_ret(meta: &ParseNestedMeta) -> syn::Result<Ret> {
    let mut metric = None;
    let mut unit = None;
    let mut direction = None;
    meta.parse_nested_meta(|option| {
        let path = &option.path;
        if path.is_ident("metric") {
            set(&option, &mut metric, option.value()?.parse()?)
        } else if path.is_ident("unit") {
            set(&option, &mut unit, option.value()?.parse()?)
        } else if path.is_ident("higher_is_better") || path.is_ident("lower_is_better") {
            set(&option, &mut direction, path.require_ident()?.clone())
        } else {
            Err(option.error("expected `metric`, `unit`, `higher_is_better` or `lower_is_better`"))
        }
    })?;
    let Some(metric) = metric else {
        return Err(meta.error("expected a metric name, like `ret(metric = \"accuracy\")`"));
    };
    Ok(Ret {
        metric,
        unit,
        direction,
    })
}

fn set<T>(meta: &ParseNestedMeta, slot: &mut Option<T>, value: T) -> syn::Result<()> {
    if slot.is_some() {
        return Err(meta.error("this option is already set"));
    }
    *slot = Some(value);
    Ok(())
}

fn expand(options: Options, mut function: ItemFn) -> syn::Result<TokenStream2> {
    let sig = &function.sig;
    if let Some(constness) = sig.constness {
        return Err(syn::Error::new(
            constness.span,
            "`#[instrument]` can't be used on a `const fn`",
        ));
    }
    let is_async = sig.asyncness.is_some();
    let output = match &sig.output {
        ReturnType::Type(_, ty) => Some(&**ty),
        ReturnType::Default => None,
    };
    let err = options.err.unwrap_or_else(|| output.is_some_and(is_result));
    if err && output.is_none() {
        return Err(syn::Error::new(
            sig.ident.span(),
            "`err` needs a function that returns a `Result`",
        ));
    }

    let name = match &options.name {
        Some(name) => name.to_token_stream(),
        None => sig.ident.unraw().to_string().to_token_stream(),
    };
    let builder = builder(&options, name);
    let task = Ident::new("__tracking_task", Span::mixed_site());
    let ret = Ident::new("__tracking_ret", Span::mixed_site());
    let cancel = Ident::new("__tracking_cancel", Span::mixed_site());
    let block = &function.block;

    let body = if !err && options.ret.is_none() {
        if is_async {
            quote! {
                let #task = #builder.start();
                let #cancel = ::tracking::__private::CancelOnDrop::new(&#task);
                let #ret = ::tracking::Instrument::instrument(async move #block, #task).await;
                #cancel.finish();
                #ret
            }
        } else {
            quote! {
                let #task = #builder.entered();
                #block
            }
        }
    } else {
        // `impl Trait` can't be written as the type of a variable.
        let annotation = output.filter(|ty| !mentions_impl(ty.to_token_stream()));
        let finish = finish(&options, err, &task, &ret, output);
        if is_async {
            let annotation = annotation.map(|ty| quote!(: #ty));
            quote! {
                let #task = #builder.start();
                let #cancel = ::tracking::__private::CancelOnDrop::new(&#task);
                let #ret #annotation = ::tracking::Instrument::instrument(
                    async move #block,
                    ::core::clone::Clone::clone(&#task),
                )
                .await;
                #cancel.finish();
                #finish
                #ret
            }
        } else {
            let annotation = annotation.map(|ty| quote!(-> #ty));
            quote! {
                let #task = #builder.entered();
                // The closure catches `return` and `?`, so the value can be checked.
                let #ret = ::tracking::__private::call_once(move || #annotation #block);
                #finish
                #ret
            }
        }
    };
    *function.block = syn::parse2::<Block>(quote!({ #body }))?;
    Ok(function.into_token_stream())
}

fn builder(options: &Options, name: TokenStream2) -> TokenStream2 {
    let builder = Ident::new("__tracking_builder", Span::mixed_site());
    let start = if options.measure {
        quote!(::tracking::measure(#name))
    } else {
        quote!(::tracking::task(#name))
    };
    let parent = options
        .parent
        .as_ref()
        .map(|parent| quote_spanned!(parent.span()=> .child_of(&#parent)));
    let unit = options
        .unit
        .as_ref()
        .map(|unit| quote_spanned!(unit.span()=> .unit(#unit)));
    let fields = options.fields.iter().map(|(key, value)| {
        quote_spanned!(value.span()=> .field(#key, ::tracking::__private::value(&#value)))
    });
    let total = options
        .total
        .as_ref()
        .map(|total| quote_spanned!(total.span()=> .total(::tracking::__private::total(#total))));
    if options.fields.is_empty() && options.total.is_none() {
        return quote!(#start #parent #unit);
    }
    quote! {{
        let mut #builder = #start #parent #unit;
        if !#builder.is_disabled() {
            #builder = #builder #(#fields)* #total;
        }
        #builder
    }}
}

/// Returns the code that fails the task or records the return value as a metric.
fn finish(
    options: &Options,
    err: bool,
    task: &Ident,
    ret: &Ident,
    output: Option<&Type>,
) -> TokenStream2 {
    let span = output.map_or_else(Span::call_site, |ty| ty.span());
    let value = Ident::new("value", Span::mixed_site());
    let error = Ident::new("error", Span::mixed_site());
    let record = options.ret.as_ref().map(|metric| {
        let Ret {
            metric,
            unit,
            direction,
        } = metric;
        let unit = unit.as_ref().map(|unit| quote!(.unit(#unit)));
        let direction = direction.as_ref().map(|direction| quote!(.#direction()));
        quote_spanned! {span=>
            #task.metric(#metric) #unit #direction
                .record(::tracking::__private::metric(#value));
        }
    });
    let fail = quote_spanned!(span=> ::tracking::__private::fail(&#task, #error););
    match (err, record) {
        (true, Some(record)) => quote! {
            match &#ret {
                ::core::result::Result::Ok(#value) => { #record }
                ::core::result::Result::Err(#error) => { #fail }
            }
        },
        (true, None) => quote! {
            if let ::core::result::Result::Err(#error) = &#ret {
                #fail
            }
        },
        (false, Some(record)) => quote! {
            let #value = &#ret;
            #record
        },
        (false, None) => TokenStream2::new(),
    }
}

fn is_result(ty: &Type) -> bool {
    let Type::Path(path) = ty else {
        return false;
    };
    let last = path.path.segments.last();
    path.qself.is_none() && last.is_some_and(|segment| segment.ident == "Result")
}

fn mentions_impl(tokens: TokenStream2) -> bool {
    tokens.into_iter().any(|token| match token {
        TokenTree::Ident(ident) => ident == "impl",
        TokenTree::Group(group) => mentions_impl(group.stream()),
        _ => false,
    })
}
