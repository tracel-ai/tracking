# tracking-core

The core of [`tracking`](https://docs.rs/tracking), which reports what a program is doing as a
tree of tasks: the task handle, the records a subscriber receives, attribute values and the
`Subscriber` trait.

Programs and libraries that report use `tracking`, which re-exports everything here. Depend on
this crate to write a subscriber:

```rust
use tracking_core::Subscriber;
use tracking_core::record::Record;

struct Printer;

impl Subscriber for Printer {
    fn on_record(&self, record: &Record) {
        if let Record::TaskStart(task) = record {
            eprintln!("started {} {}", task.name(), task.attributes());
        }
    }
}
```

The global subscriber and the current task live in this crate, so every crate of a program that
reports must use the same minor version of it to share one tree.

## License

Apache-2.0 or MIT, at your option.
