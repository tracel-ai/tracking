//! The `#[instrument]` attribute for `tracking`.
//!
//! Use it through `tracking`, which re-exports it as `tracking::instrument`.

use proc_macro::TokenStream;
use proc_macro2::{Ident, Span, TokenStream as TokenStream2, TokenTree};
use quote::{ToTokens, quote, quote_spanned};
use syn::ext::IdentExt;
use syn::meta::ParseNestedMeta;
use syn::spanned::Spanned;
use syn::{
    Block, Expr, GenericArgument, ItemFn, LitBool, PathArguments, ReturnType, Stmt, Token, Type,
    TypeParamBound, parse_macro_input, token,
};

/// Runs a function inside a task.
///
/// The task is named after the function, and its parent is the caller's current task. It
/// is current while the function runs, so tasks started in the function nest under it.
///
/// ```
/// #[tracking::instrument(attrs(path))]
/// fn load(path: &str) -> std::io::Result<String> {
///     std::fs::read_to_string(path)
/// }
/// ```
///
/// If the function returns a `Result`, the task fails when it returns `Err`. The reason is
/// the error's `Display` output, or its `Debug` output if it has no `Display`, or its type's
/// name if it has neither. In a generic function, the bounds on the error type decide which,
/// not the type it is called with: with `E: Debug`, the reason is the `Debug` output even
/// for an error that has `Display`. The return type counts as a `Result` if its last path
/// segment is `Result`, like `io::Result<()>` or `anyhow::Result<()>`.
///
/// # Options
///
/// - `name = "..."` names the task. The default is the function's name.
/// - `attrs(arg, key = expr)` adds attributes. `arg` records the argument `arg`, and
///   `key = expr` records an expression. A value is anything that implements
///   `tracking::ToValue`, or a reference to one: numbers, booleans, strings, paths, lists
///   and maps. Attributes are only evaluated when a subscriber is installed.
/// - `total = expr` sets the total number of steps. Call `tracking::inc` in the body to
///   advance it. A negative total leaves it unknown. `unit = "..."` sets the unit of the
///   steps, like `"B"` for bytes.
/// - `parent = expr` makes the task a child of the task `expr` instead of the current
///   task.
/// - `ret(metric = "...")` records the return value as a metric of the task. It also takes
///   `unit = "..."` and `higher_is_better` or `lower_is_better`. The value is anything that
///   implements `tracking::MetricValue`: a number, or a `Duration`, which is converted to
///   `unit`, or is in seconds without one.
/// - `ret(output = "...")` records the return value as an output of the task: something it
///   produced, like a path, a URL or an id. The value is anything that implements
///   `tracking::ToValue`.
///
///   With either, if the function returns a `Result`, the `Ok` value is recorded.
/// - `result` handles the return value as a `Result`, for an alias with another name.
///   `result = false` stops `Err` from failing the task. `ret` still records only the `Ok`
///   value.
///
/// ```
/// use std::path::PathBuf;
/// use std::time::{Duration, Instant};
///
/// # fn import(_: &str) -> std::io::Result<()> { Ok(()) }
/// #[tracking::instrument(name = "import", attrs(files = files.len()), total = files.len())]
/// fn import_all(files: &[&str]) -> std::io::Result<()> {
///     for file in files {
///         import(file)?;
///         tracking::inc(1);
///     }
///     Ok(())
/// }
///
/// #[tracking::instrument(attrs(target), ret(output = "binary"))]
/// fn build(target: &str) -> std::io::Result<PathBuf> {
///     Ok(PathBuf::from(format!("target/{target}/release/app")))
/// }
///
/// #[tracking::instrument(attrs(url), ret(metric = "latency", unit = "ms", lower_is_better))]
/// fn ping(url: &str) -> Duration {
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
/// parent for a future spawned elsewhere, run it with `in_current_task`:
///
/// ```
/// use tracking::TrackFuture;
///
/// #[tracking::instrument(attrs(url))]
/// async fn download(url: &str) -> Result<Vec<u8>, std::io::Error> {
///     Ok(Vec::new())
/// }
///
/// # fn spawn<F>(_: F) {}
/// spawn(download("https://example.com").in_current_task());
/// ```
///
/// A function that ends with `Box::pin(async move { ... })` is handled like an `async fn`, so
/// the attribute also works on the methods of an `#[async_trait]` impl. The type the future
/// gives is read from a return type of `Pin<Box<dyn Future<Output = T>>>` or `BoxFuture<T>`.
/// For an alias with another name, `result` says that it gives a `Result`. A function that
/// returns a future in any other way has a task that ends when the function returns, before
/// the future runs.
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
    attrs: Vec<(String, Expr)>,
    total: Option<Expr>,
    unit: Option<Expr>,
    parent: Option<Expr>,
    result: Option<bool>,
    ret: Option<Ret>,
}

/// What the return value is recorded as.
enum Ret {
    Metric {
        name: Expr,
        unit: Option<Expr>,
        direction: Option<Ident>,
    },
    Output {
        name: Expr,
    },
}

impl Options {
    fn parse(&mut self, meta: ParseNestedMeta) -> syn::Result<()> {
        let Some(key) = meta.path.get_ident() else {
            return Err(meta.error("expected an option, like `name` or `attrs`"));
        };
        match key.to_string().as_str() {
            "name" => set(&meta, &mut self.name, meta.value()?.parse()?),
            "total" => set(&meta, &mut self.total, meta.value()?.parse()?),
            "unit" => set(&meta, &mut self.unit, meta.value()?.parse()?),
            "parent" => set(&meta, &mut self.parent, meta.value()?.parse()?),
            "result" => {
                let on = if meta.input.peek(Token![=]) {
                    meta.value()?.parse::<LitBool>()?.value
                } else {
                    true
                };
                set(&meta, &mut self.result, on)
            }
            "attrs" => meta.parse_nested_meta(|attr| {
                let ident = attr.path.require_ident()?;
                let value = if attr.input.peek(Token![=]) {
                    attr.value()?.parse()?
                } else {
                    syn::parse_quote!(#ident)
                };
                self.attrs.push((ident.unraw().to_string(), value));
                Ok(())
            }),
            "ret" => {
                if !meta.input.peek(token::Paren) {
                    return Err(
                        meta.error("expected `ret(metric = \"...\")` or `ret(output = \"...\")`")
                    );
                }
                let ret = parse_ret(&meta)?;
                set(&meta, &mut self.ret, ret)
            }
            _ => Err(meta
                .error("expected `name`, `attrs`, `total`, `unit`, `parent`, `ret` or `result`")),
        }
    }
}

fn parse_ret(meta: &ParseNestedMeta) -> syn::Result<Ret> {
    let mut metric = None;
    let mut output = None;
    let mut unit = None;
    let mut direction = None;
    meta.parse_nested_meta(|option| {
        let path = &option.path;
        if path.is_ident("metric") {
            set(&option, &mut metric, option.value()?.parse()?)
        } else if path.is_ident("output") {
            set(&option, &mut output, option.value()?.parse()?)
        } else if path.is_ident("unit") {
            set(&option, &mut unit, option.value()?.parse()?)
        } else if path.is_ident("higher_is_better") || path.is_ident("lower_is_better") {
            set(&option, &mut direction, path.require_ident()?.clone())
        } else {
            Err(option.error(
                "expected `metric`, `output`, `unit`, `higher_is_better` or `lower_is_better`",
            ))
        }
    })?;
    match (metric, output) {
        (Some(name), None) => Ok(Ret::Metric {
            name,
            unit,
            direction,
        }),
        (None, Some(name)) if unit.is_none() && direction.is_none() => Ok(Ret::Output { name }),
        (None, Some(_)) => {
            Err(meta
                .error("`unit`, `higher_is_better` and `lower_is_better` are only for `metric`"))
        }
        (Some(_), Some(_)) => Err(meta.error("expected either `metric` or `output`, not both")),
        (None, None) => Err(meta.error(
            "expected a name, like `ret(metric = \"latency\")` or `ret(output = \"image\")`",
        )),
    }
}

fn set<T>(meta: &ParseNestedMeta, slot: &mut Option<T>, value: T) -> syn::Result<()> {
    if slot.is_some() {
        return Err(meta.error("this option is already set"));
    }
    *slot = Some(value);
    Ok(())
}

fn expand(options: Options, mut function: ItemFn) -> syn::Result<TokenStream2> {
    let ItemFn { sig, block, .. } = &mut function;
    if let Some(constness) = sig.constness {
        return Err(syn::Error::new(
            constness.span,
            "`#[instrument]` can't be used on a `const fn`",
        ));
    }
    let returned = match &sig.output {
        ReturnType::Type(_, ty) => Some(&**ty),
        ReturnType::Default => None,
    };
    let name = match &options.name {
        Some(name) => name.to_token_stream(),
        None => sig.ident.unraw().to_string().to_token_stream(),
    };
    let builder = builder(&options, name);
    if sig.asyncness.is_some() {
        let ending = Ending::new(&options, returned);
        check_result(&options, returned, sig.ident.span())?;
        **block = async_body(&options, &builder, ending, returned, block)?;
    } else if let Some(future) = boxed_future(block) {
        let output = returned.and_then(future_output);
        let ending = Ending::new(&options, output);
        *future = async_body(&options, &builder, ending, output, future)?;
    } else {
        let ending = Ending::new(&options, returned);
        check_result(&options, returned, sig.ident.span())?;
        **block = sync_body(&options, &builder, ending, returned, block)?;
    }
    Ok(function.into_token_stream())
}

/// How the return value ends the task.
#[derive(Clone, Copy)]
struct Ending {
    /// `Err` fails the task.
    fails: bool,
    /// Only the `Ok` value is recorded. `result = false` keeps this.
    unwraps: bool,
}

impl Ending {
    fn new(options: &Options, output: Option<&Type>) -> Ending {
        let named_result = output.is_some_and(is_result);
        let fails = options.result.unwrap_or(named_result);
        Ending {
            fails,
            unwraps: fails || named_result,
        }
    }
}

fn check_result(options: &Options, output: Option<&Type>, span: Span) -> syn::Result<()> {
    match (options.result, output) {
        (Some(true), None) => Err(syn::Error::new(
            span,
            "`result` needs a function that returns a `Result`",
        )),
        _ => Ok(()),
    }
}

fn sync_body(
    options: &Options,
    builder: &TokenStream2,
    ending: Ending,
    output: Option<&Type>,
    block: &Block,
) -> syn::Result<Block> {
    let task = task_ident();
    if !ending.fails && options.ret.is_none() {
        // The statements alone: a block of one expression would be linted as unused braces.
        let statements = &block.stmts;
        return syn::parse2(quote!({
            let #task = #builder.entered();
            #(#statements)*
        }));
    }
    let ret = ret_ident();
    let annotation = annotation(output).map(|ty| quote!(-> #ty));
    let finish = finish(options, ending, &task, &ret, output);
    syn::parse2(quote!({
        let #task = #builder.entered();
        // The closure catches `return` and `?`, so the value can be checked.
        let #ret = ::tracking::__private::call_once(move || #annotation #block);
        #finish
        #ret
    }))
}

/// The body of an async function or block, whose task starts when it is first polled.
fn async_body(
    options: &Options,
    builder: &TokenStream2,
    ending: Ending,
    output: Option<&Type>,
    block: &Block,
) -> syn::Result<Block> {
    let (task, ret) = (task_ident(), ret_ident());
    let annotation = annotation(output)
        .filter(|_| ending.fails || options.ret.is_some())
        .map(|ty| quote!(: (#ty, ::tracking::Task)));
    let finish = finish(options, ending, &task, &ret, output);
    syn::parse2(quote!({
        let #task = #builder.start();
        let (#ret, #task) #annotation = ::tracking::__private::instrument_future(
            async move #block,
            #task,
        )
        .await;
        #finish
        ::core::mem::drop(#task);
        #ret
    }))
}

fn task_ident() -> Ident {
    Ident::new("__tracking_task", Span::mixed_site())
}

fn ret_ident() -> Ident {
    Ident::new("__tracking_ret", Span::mixed_site())
}

/// The return type, unless it has an `impl Trait`, which can't be the type of a variable.
fn annotation(output: Option<&Type>) -> Option<&Type> {
    output.filter(|ty| !mentions_impl(ty.to_token_stream()))
}

/// Returns the async block of a function that ends with `Box::pin(async move { ... })`, as
/// `#[async_trait]` writes an `async fn`.
fn boxed_future(block: &mut Block) -> Option<&mut Block> {
    let Stmt::Expr(Expr::Call(call), None) = block.stmts.last_mut()? else {
        return None;
    };
    if !is_box_pin(&call.func) || call.args.len() != 1 {
        return None;
    }
    match call.args.first_mut()? {
        Expr::Async(future) if future.capture.is_some() => Some(&mut future.block),
        _ => None,
    }
}

fn is_box_pin(function: &Expr) -> bool {
    let Expr::Path(function) = function else {
        return false;
    };
    let mut segments = function.path.segments.iter().rev();
    segments.next().is_some_and(|last| last.ident == "pin")
        && segments.next().is_some_and(|parent| parent.ident == "Box")
}

/// Returns `T` in `Pin<Box<dyn Future<Output = T>>>` or `BoxFuture<'_, T>`.
fn future_output(ty: &Type) -> Option<&Type> {
    match ty {
        Type::Path(path) => {
            let last = path.path.segments.last()?;
            let PathArguments::AngleBracketed(arguments) = &last.arguments else {
                return None;
            };
            let argument = arguments
                .args
                .iter()
                .rev()
                .find_map(|argument| match argument {
                    GenericArgument::Type(ty) => Some(ty),
                    _ => None,
                })?;
            match last.ident.to_string().as_str() {
                "Pin" | "Box" => future_output(argument),
                "BoxFuture" | "LocalBoxFuture" => Some(argument),
                _ => None,
            }
        }
        Type::TraitObject(object) => object.bounds.iter().find_map(|bound| {
            let TypeParamBound::Trait(bound) = bound else {
                return None;
            };
            let last = bound.path.segments.last()?;
            let PathArguments::AngleBracketed(arguments) = &last.arguments else {
                return None;
            };
            arguments.args.iter().find_map(|argument| match argument {
                GenericArgument::AssocType(output) if output.ident == "Output" => Some(&output.ty),
                _ => None,
            })
        }),
        _ => None,
    }
}

fn builder(options: &Options, name: TokenStream2) -> TokenStream2 {
    let builder = Ident::new("__tracking_builder", Span::mixed_site());
    let start = match &options.parent {
        Some(parent) => {
            quote_spanned!(parent.span()=> ::tracking::__private::child_task(#name, &#parent))
        }
        None => quote!(::tracking::task(#name)),
    };
    let unit = options
        .unit
        .as_ref()
        .map(|unit| quote_spanned!(unit.span()=> .unit(#unit)));
    let attr_count = options.attrs.len();
    let reserve = (attr_count > 0).then(
        || quote!(let #builder = ::tracking::__private::reserve_attrs(#builder, #attr_count);),
    );
    let attrs = options
        .attrs
        .iter()
        .map(|(key, value)| quote_spanned!(value.span()=> .attr(#key, &#value)));
    let enabled = match &options.total {
        Some(total) => {
            quote_spanned!(total.span()=> ::tracking::__private::total(#builder, #total))
        }
        None => quote!(#builder),
    };
    if options.attrs.is_empty() && options.total.is_none() {
        return quote!(#start #unit);
    }
    quote! {{
        let #builder = #start #unit;
        if #builder.is_disabled() {
            #builder
        } else {
            #reserve
            let #builder = #builder #(#attrs)*;
            #enabled
        }
    }}
}

/// Returns the code that fails the task or records the return value.
fn finish(
    options: &Options,
    Ending { fails, unwraps }: Ending,
    task: &Ident,
    ret: &Ident,
    output: Option<&Type>,
) -> TokenStream2 {
    let span = output.map_or_else(Span::call_site, |ty| ty.span());
    let value = Ident::new("value", Span::mixed_site());
    let error = Ident::new("error", Span::mixed_site());
    let record = options.ret.as_ref().map(|ret| match ret {
        Ret::Metric {
            name,
            unit,
            direction,
        } => {
            let unit = unit.as_ref().map(|unit| quote!(.unit(#unit)));
            let direction = direction.as_ref().map(|direction| quote!(.#direction()));
            quote_spanned! {span=>
                #task.metric(#name) #unit #direction
                    .record(#value);
            }
        }
        Ret::Output { name } => quote_spanned! {span=>
            #task.output(#name, #value).record();
        },
    });
    let fail = quote_spanned! {span=>
        #[allow(unused_imports)]
        use ::tracking::__private::{ByDebug as _, ByDisplay as _, ByType as _};
        ::tracking::__private::fail(&#task, (&&&::tracking::__private::Reason(#error)).reason());
    };
    let body = match (fails, record) {
        (false, Some(record)) if unwraps => quote! {
            if let ::core::result::Result::Ok(#value) = &#ret {
                #record
            }
        },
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
        (false, None) => return TokenStream2::new(),
    };
    quote! {
        if !#task.is_disabled() {
            #body
        }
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
