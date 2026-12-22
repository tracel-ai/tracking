//! `#[instrument]` adds no warning to the functions it is put on.

#![cfg(feature = "macros")]
#![deny(warnings, clippy::all)]

/// The compiler lints the braces of a body on one line, which rustfmt would split.
#[rustfmt::skip]
mod one_line {
    use std::future::Future;
    use std::pin::Pin;

    #[tracking::instrument]
    pub fn expression(x: u8) -> u8 { x + 1 }

    #[tracking::instrument]
    pub fn nothing() {}

    #[tracking::instrument]
    pub fn never() -> ! { panic!("stop") }

    #[tracking::instrument(attrs(x), total = 1)]
    pub fn options(x: u8) -> u8 { x }

    #[tracking::instrument(ret(metric = "size"))]
    pub fn metric() -> usize { 5 }

    #[tracking::instrument]
    pub fn result() -> Result<u8, String> { Ok(1) }

    #[tracking::instrument]
    pub async fn future() -> u8 { 1 }

    #[tracking::instrument]
    pub async fn future_result() -> Result<u8, String> { Ok(1) }

    #[tracking::instrument]
    pub fn boxed() -> Pin<Box<dyn Future<Output = u8>>> { Box::pin(async move { 1 }) }

    #[async_trait::async_trait]
    pub trait Run {
        async fn run(&self) -> Result<u8, String>;
    }

    pub struct Service;

    #[async_trait::async_trait]
    impl Run for Service {
        #[tracking::instrument]
        async fn run(&self) -> Result<u8, String> { Ok(1) }
    }
}

#[test]
fn instrumented_functions_compile_without_warnings() {
    use one_line::{Run, Service, boxed, future, future_result};

    let _: fn() -> ! = one_line::never;
    drop((future(), future_result(), boxed(), Service.run()));
    one_line::nothing();
    let _ = one_line::result();

    let sum = one_line::expression(1) + one_line::options(1);

    assert_eq!((sum, one_line::metric()), (3, 5));
}
