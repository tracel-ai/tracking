# Report format

A report is a [JSON Lines](https://jsonlines.org) file: one JSON object per line.
`tracking-jsonl` reads and writes it, and other languages can write to the same file.

This document describes version 1.

## Lines

Every line has a `type` key. Times are seconds since the Unix epoch, and durations are
seconds.

The `time` of a line can be earlier than that of a line before it, even within one process: each
thread takes the time of what it reports before it is written. Lines about one task still come in
the order `task_start`, the rest, `task_end`.

| `type` | Keys | |
| --- | --- | --- |
| `process` | `version`, `origin`, `pid`, `parent`?, `cwd`?, `time` | A process started writing. Comes before its other lines. |
| `task_start` | `task`, `parent`?, `name`, `attributes`?, `unit`?, `time` | A task started. |
| `task_update` | `task`, `done`?, `total`?, `message`?, `attributes`?, `time` | A task's progress or attributes changed. |
| `metric` | `task` or `origin`, `name`, `value`, `unit`?, `better`?, `attributes`?, `time` | A number was measured. |
| `event` | `task` or `origin`, `name`, `attributes`?, `time` | Something happened, like a retry or a skipped row. |
| `output` | `task` or `origin`, `name`, `value`?, `attributes`?, `time` | Something was produced: a file, a URL, an id, a version. |
| `task_end` | `task`, `outcome`, `reason`?, `duration`?, `time` | A task ended. |

Keys marked `?` are optional.

- `task` is the id of the task the line is about. In `task_start` it is the new task's id.
- `attributes` is an object. Its values can be any JSON: numbers, strings, booleans,
  `null`, arrays and objects. A line with an attribute of more than 125 arrays or objects
  inside each other is invalid to `tracking-jsonl`. So is one where `attributes` itself is
  `null`: leave the key out instead.
- `unit` in `task_start` is the unit of the task's steps, like `"B"` for bytes. In `metric`
  it is the unit of the value, like `"ms"`.
- In `task_update`, `done`, `total` and `message` come together. A line with `done` gives
  the task's whole progress, and a missing `total` or `message` then means it has none.
  `done` and `total` are whole numbers, zero or more. A fraction makes the line invalid, `2.0`
  included.
  `attributes` holds only the attributes that changed; the others keep their values.
- A metric recorded several times is a series, in the order of its lines. Its
  `attributes` say what each value was measured on, like a file or a batch.
- `better` is `"higher"` or `"lower"`.
- An output's `value` can be any JSON value, nested as deep as an attribute. A missing `value`
  means `null`. A task can record several outputs with the same `name`, like one for each file
  it wrote.
- `outcome` is `"succeeded"`, `"failed"`, `"panicked"` or `"cancelled"`. `reason` is set
  when it failed. A cancelled task stopped before it finished, without failing.
- `duration` in `task_end` is measured with a monotonic clock. Readers fall back to the
  difference between the end and start times when it is missing.
- A `metric`, `event` or `output` without `task` was recorded with no current task. It
  has `origin` instead, the origin of the process that wrote it (see Ids).
- A relative path in an output's `value` is relative to the `cwd` of the process that
  wrote it.

JSON has no NaN or infinities. A float that is one of them is written as the string
`"NaN"`, `"Infinity"` or `"-Infinity"`. In a metric's `value` those strings are read as
floats. In `attributes` and in an output's `value` they stay strings.

```json
{"type":"process","version":1,"origin":"3e56eb84a1c0d27f","pid":4120,"cwd":"/home/me/project","time":1764770000.12}
{"type":"task_start","task":"3e56eb84a1c0d27f.1","name":"import","attributes":{"database":"analytics","options":{"batch":500,"upsert":true}},"time":1764770000.13}
{"type":"task_update","task":"3e56eb84a1c0d27f.1","done":2,"total":3,"message":"orders.csv","time":1764770001.0}
{"type":"metric","task":"3e56eb84a1c0d27f.1","name":"rows_per_second","value":48000,"attributes":{"file":"users.csv"},"time":1764770001.1}
{"type":"metric","task":"3e56eb84a1c0d27f.1","name":"error_rate","value":0.002,"better":"lower","time":1764770001.2}
{"type":"event","task":"3e56eb84a1c0d27f.1","name":"skipped_row","attributes":{"file":"orders.csv","line":18},"time":1764770001.25}
{"type":"output","task":"3e56eb84a1c0d27f.1","name":"table","value":"analytics.users","attributes":{"rows":12000},"time":1764770001.28}
{"type":"task_end","task":"3e56eb84a1c0d27f.1","outcome":"succeeded","duration":1.17,"time":1764770001.3}
```

## Ids

Each process writing to a report picks an `origin` that no other process uses and that
contains no `.`. `tracking` uses sixteen random hex digits. Task ids are `<origin>.<n>`,
where `n` is unique within the process.

A process can pass one of its tasks to a child process in the `TRACKING_PARENT` environment
variable. The child writes it as the `parent` of its `process` line. The parent of a task
is then:

1. the `parent` in its `task_start` line, if there is one;
2. otherwise, the `parent` of its process;
3. otherwise, or if that task isn't in the report, the task is a root.

A child's lines can come before its parent's, so readers should link tasks after reading
all lines.

By convention, a program writes a report when the `TRACKING_REPORT` environment variable
holds a path. Child processes inherit it and append to the same file.

## Writing

Open the file in append mode and write each batch of lines with a single `write` call, so
lines from different processes don't get mixed. Write the `process` line first. After a write that
failed, begin the next one with a newline, so it isn't glued to half a line.

## Reading

Readers should skip lines that aren't valid JSON or valid UTF-8 (a process killed while writing
can leave half a line, cut anywhere), skip blank lines, skip lines with an unknown `type`, and ignore unknown keys. Unknown enum
values, like a new `outcome`, should be read as unknown rather than rejected. Lines that
belong to a process whose `version` is newer than the reader's should be skipped: those
whose `task` starts with that process's origin, and those whose `origin` is it. Read
`version` and `origin` from a `process` line even when the rest of it doesn't parse, since a
newer version may change it.

A task listed as its own ancestor, which only a broken file can do, should be read as a
root.

New versions can add types, keys and values. Changing the meaning of existing ones requires
a new `version`.

## Python example

```python
import json, math, os, time, uuid

def number(value):
    if math.isnan(value):
        return "NaN"
    if math.isinf(value):
        return "Infinity" if value > 0 else "-Infinity"
    return value

class Report:
    def __init__(self, path=os.environ.get("TRACKING_REPORT")):
        self.file = open(path, "a") if path else None
        self.origin = uuid.uuid4().hex[:16]
        self.next_id = 0
        self.write("process", version=1, origin=self.origin, pid=os.getpid(),
                   parent=os.environ.get("TRACKING_PARENT"), cwd=os.getcwd())

    def write(self, type, **keys):
        if self.file:
            line = {"type": type, **{k: v for k, v in keys.items() if v is not None}}
            line["time"] = time.time()
            self.file.write(json.dumps(line) + "\n")
            self.file.flush()

    def start(self, name, parent=None, **attributes):
        self.next_id += 1
        task = f"{self.origin}.{self.next_id}"
        self.write("task_start", task=task, parent=parent, name=name,
                   attributes=attributes or None)
        return task

    def metric(self, task, name, value, **keys):
        self.write("metric", task=task, name=name, value=number(value), **keys)

    def output(self, task, name, value, **attributes):
        self.write("output", task=task, name=name, value=value, attributes=attributes or None)

    def end(self, task, reason=None):
        self.write("task_end", task=task, outcome="failed" if reason else "succeeded",
                   reason=reason)


report = Report()
task = report.start("migrate", database="billing", steps=["add_column", "backfill"])
report.metric(task, "rows_backfilled", 120000)
report.output(task, "schema_version", 42)
report.end(task)
```
