# tracking-jsonl

Writes the tasks a program reports with [`tracking`](https://docs.rs/tracking) to a JSON Lines
file, and reads such a file back as a tree.

```rust
use tracking_jsonl::JsonlSubscriber;

let (jsonl, _guard) = JsonlSubscriber::append("report.jsonl")?;
tracking::set_global_subscriber(jsonl)?;
```

```rust
let report = tracking_jsonl::Report::read("report.jsonl")?;
print!("{report}");
```

`JsonlSubscriber::from_env` writes a report only when the `TRACKING_REPORT` environment variable
holds a path. Child processes can append to the same file, and their tasks nest under the task
that started them.

[FORMAT.md](https://github.com/tracel-ai/tracking/blob/main/FORMAT.md) describes the format, so
other languages can write reports too.

## License

Apache-2.0 or MIT, at your option.
