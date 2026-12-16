/// Returns a builder for a task with fields.
///
/// `task!("epoch", index = i)` is short for `task("epoch").field("index", i)`.
///
/// ```
/// let backend = "cuda";
/// for epoch in 0..3u64 {
///     let _epoch = tracking::task!("epoch", index = epoch, backend = backend).entered();
/// }
/// ```
#[macro_export]
macro_rules! task {
    ($name:expr $(, $field:ident = $value:expr)* $(,)?) => {
        $crate::task($name) $( .field(::core::stringify!($field), $value) )*
    };
}

/// Returns a builder for a measured region with fields.
///
/// `measure!("matmul", size = n)` is short for `measure("matmul").field("size", n)`.
///
/// ```
/// let _matmul = tracking::measure!("matmul", size = 4096u64).entered();
/// ```
#[macro_export]
macro_rules! measure {
    ($name:expr $(, $field:ident = $value:expr)* $(,)?) => {
        $crate::measure($name) $( .field(::core::stringify!($field), $value) )*
    };
}
