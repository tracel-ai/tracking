# tracking-term

Shows the tasks a program reports with [`tracking`](https://docs.rs/tracking) as a tree in the
terminal.

```rust
use tracking_term::TerminalSubscriber;

let terminal = TerminalSubscriber::stderr();
tracking::set_global_subscriber(terminal.clone())?;

let import = tracking::task("import").total(3).entered();
terminal.suspend(|| println!("reading users.csv"));
import.inc(1);
```

```text
reading users.csv
import  … 4.12s  ██████░░░░░░░░░░░░░░ 1/3
```

The open tasks are redrawn while they run, and the whole tree is printed when a top-level task
ends. A redraw erases what else was written to the terminal in the meantime, so print through
`suspend` while tasks run.

`LiveTree` shows the tasks of other processes the same way, from the lines of their
[reports](https://docs.rs/tracking-jsonl).

## License

Apache-2.0 or MIT, at your option.
