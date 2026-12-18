/// Returns a builder for a task with attributes.
///
/// `task!("shard", index = i)` is short for `task("shard").attr("index", &i)`, and a name
/// alone, like `task!("load", path)`, records the variable of that name. A name with dots
/// or dashes is written as a string: `"http.method" = method`. The values are only evaluated
/// when a subscriber is installed.
///
/// `parent = task` right after the name sets the parent, like
/// [`child_of`](crate::TaskBuilder::child_of). It has to come first, because the parent
/// decides whether the task is enabled. An attribute named `parent` is written as a
/// string: `"parent" = value`.
///
/// ```
/// let bucket = "s3://exports";
/// let upload = tracking::task("upload").start();
/// for index in 0..3u64 {
///     let _shard = tracking::task!("shard", parent = upload, index, bucket).entered();
/// }
/// ```
#[macro_export]
macro_rules! task {
    (@count) => { 0usize };
    (@count $key:ident = $value:expr $(, $($rest:tt)*)?) => {
        1usize + $crate::task!(@count $($($rest)*)?)
    };
    (@count $key:literal = $value:expr $(, $($rest:tt)*)?) => {
        1usize + $crate::task!(@count $($($rest)*)?)
    };
    (@count $key:ident $(, $($rest:tt)*)?) => {
        1usize + $crate::task!(@count $($($rest)*)?)
    };
    (@attrs $builder:expr;) => { $builder };
    (@attrs $builder:expr; $key:ident = $value:expr $(, $($rest:tt)*)?) => {
        $crate::task!(@attrs $builder.attr(::core::stringify!($key), &$value); $($($rest)*)?)
    };
    (@attrs $builder:expr; $key:literal = $value:expr $(, $($rest:tt)*)?) => {
        $crate::task!(@attrs $builder.attr($key, &$value); $($($rest)*)?)
    };
    (@attrs $builder:expr; $key:ident $(, $($rest:tt)*)?) => {
        $crate::task!(@attrs $builder.attr(::core::stringify!($key), &$key); $($($rest)*)?)
    };
    ($name:expr, parent = $parent:expr $(,)?) => {
        $crate::__private::child_task($name, &$parent)
    };
    ($name:expr, parent = $parent:expr, $($attrs:tt)+) => {{
        let builder = $crate::__private::child_task($name, &$parent);
        if builder.is_disabled() {
            builder
        } else {
            let builder = $crate::__private::reserve_attrs(builder, $crate::task!(@count $($attrs)+));
            $crate::task!(@attrs builder; $($attrs)+)
        }
    }};
    ($name:expr $(,)?) => {
        $crate::task($name)
    };
    ($name:expr, $($attrs:tt)+) => {{
        let builder = $crate::task($name);
        if builder.is_disabled() {
            builder
        } else {
            let builder = $crate::__private::reserve_attrs(builder, $crate::task!(@count $($attrs)+));
            $crate::task!(@attrs builder; $($attrs)+)
        }
    }};
}

/// Builds [`Attributes`](crate::Attributes), to nest them in another attribute.
///
/// Keys are names or strings, and values are anything that implements
/// [`ToValue`](crate::ToValue), including other `attrs!`.
///
/// ```
/// let _deploy = tracking::task("deploy")
///     .attr("service", "api")
///     .attr("rollout", tracking::attrs! { strategy: "canary", steps: [10, 50, 100] })
///     .entered();
/// ```
#[macro_export]
macro_rules! attrs {
    (@key $key:ident) => { ::core::stringify!($key) };
    (@key $key:literal) => { $key };
    (@count) => { 0usize };
    (@count $head:tt $(, $tail:tt)*) => { 1usize + $crate::attrs!(@count $($tail),*) };
    ($($key:tt : $value:expr),* $(,)?) => {{
        #[allow(unused_mut)]
        let mut attributes = $crate::__private::attributes_with_capacity($crate::attrs!(@count $($key),*));
        $( attributes.insert($crate::attrs!(@key $key), &$value); )*
        attributes
    }};
}
