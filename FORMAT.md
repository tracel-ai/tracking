# Report format

A report is a [JSON Lines](https://jsonlines.org) file: one JSON object per line.
`tracking-jsonl` reads and writes it, and other languages can write to the same file.

This document describes version 1.

## Lines

Every line has a `type` key. Times are seconds since the Unix epoch.

| `type` | Keys | |
| --- | --- | --- |
| `process` | `version`, `origin`, `pid`, `parent`?, `time` | A process started writing. Comes before its other lines. |
| `start` | `id`, `parent`?, `name`, `kind`?, `fields`?, `unit`?, `time` | A task started. |
| `progress` | `id`, `done`, `total`?, `message`?, `time` | A task's progress. Replaces any earlier progress line. |
| `metric` | `task`?, `name`, `value`, `unit`?, `better`?, `time` | A metric. |
| `point` | `task`?, `series`, `step`?, `value`, `time` | A point of a series, like the loss at a step. |
| `artifact` | `task`?, `path`, `time` | A file produced by a task. |
| `end` | `id`, `outcome`, `reason`?, `time` | A task ended. |

Keys marked `?` are optional.

- `kind` is `"work"` (the default) or `"measure"`.
- `fields` is an object of booleans, numbers and strings.
- `unit` is the unit of the task's steps, like `"B"` for bytes.
- `message` is a short line on what the task was doing, like `"compiling burn-cuda"`.
- `better` is `"higher"` or `"lower"`.
- `outcome` is `"succeeded"`, `"failed"`, `"panicked"` or `"cancelled"`. `reason` is set
  when it failed. A cancelled task stopped before it finished, without failing.
- A `metric`, `point` or `artifact` without `task` was recorded with no current task.

```json
{"type":"process","version":1,"origin":"3e56eb84a1c0d27f","pid":4120,"time":1764770000.12}
{"type":"start","id":"3e56eb84a1c0d27f.1","name":"train","kind":"work","fields":{"backend":"cuda"},"time":1764770000.13}
{"type":"progress","id":"3e56eb84a1c0d27f.1","done":2,"total":3,"time":1764770001.0}
{"type":"metric","task":"3e56eb84a1c0d27f.1","name":"val_accuracy","value":0.91,"better":"higher","time":1764770001.2}
{"type":"end","id":"3e56eb84a1c0d27f.1","outcome":"succeeded","time":1764770001.3}
```

## Ids

Each process writing to a report picks an `origin` that no other process uses. `tracking`
uses sixteen random hex digits. Task ids are `<origin>.<n>`, where `n` is unique within the
process.

A process can pass one of its tasks to a child process in the `TRACKING_PARENT` environment
variable. The child writes it as the `parent` of its `process` line. The parent of a task
is then:

1. the `parent` in its `start` line, if there is one;
2. otherwise, the `parent` of its process;
3. otherwise, or if that task isn't in the report, the task is a root.

A child's lines can come before its parent's, so readers should link tasks after reading
all lines.

## Comparing reports

Ids change from one run to the next. To compare runs, identify a task by its path: the
names of the tasks from its root down to it, each followed by its fields in braces, sorted
by key, joined by `/`:

```text
bench/matmul{dtype=f16,size=4096}
```

A metric is identified by its task's path and its name. A program that wants a metric to
be compared between runs keeps the names and fields of the tasks above it the same.

## Writing

Open the file in append mode and write each batch of lines with a single `write` call, so
lines from different processes don't get mixed. Write the `process` line first.

## Reading

Readers should skip lines that aren't valid JSON (a process killed while writing can leave
half a line), skip lines with an unknown `type`, and ignore unknown keys. Unknown enum
values, like a new `outcome`, should be read as unknown rather than rejected. New versions
can add types, keys and values. Changing the meaning of existing ones requires a new
`version`.

## Python example

```python
import json, os, time, uuid

class Report:
    def __init__(self, path=os.environ.get("TRACKING_REPORT")):
        self.file = open(path, "a") if path else None
        self.origin = uuid.uuid4().hex[:16]
        self.next_id = 0
        self.write("process", version=1, origin=self.origin, pid=os.getpid(),
                   parent=os.environ.get("TRACKING_PARENT"))

    def write(self, type, **keys):
        if self.file:
            line = {"type": type, **{k: v for k, v in keys.items() if v is not None}}
            line["time"] = time.time()
            self.file.write(json.dumps(line) + "\n")
            self.file.flush()

    def start(self, name, parent=None, **fields):
        self.next_id += 1
        id = f"{self.origin}.{self.next_id}"
        self.write("start", id=id, parent=parent, name=name, fields=fields or None)
        return id

    def end(self, id, reason=None):
        self.write("end", id=id, outcome="failed" if reason else "succeeded", reason=reason)


report = Report()
task = report.start("evaluate", dataset="imagenet")
report.write("metric", task=task, name="top1", value=0.764, better="higher")
report.end(task)
```
