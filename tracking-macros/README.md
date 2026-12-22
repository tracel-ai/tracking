# tracking-macros

The `#[instrument]` attribute of [`tracking`](https://docs.rs/tracking), which runs a function
inside a task.

Depend on `tracking` and write `#[tracking::instrument]`. The code the attribute generates calls
`tracking`, so this crate does nothing alone.

## License

Apache-2.0 or MIT, at your option.
